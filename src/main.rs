//! nutup — A background daemon that monitors a local NUT UPS instance
//! and dispatches Telegram notifications when power state transitions occur.
//!
//! # Configuration
//!
//! Configuration can be provided via:
//! 1. Environment variables (highest priority)
//! 2. TOML config file (default: `config.toml`)
//! 3. Command line argument `--config <path>` to specify config file location
//!
//! ## Environment Variables
//! - `TELEGRAM_BOT_TOKEN` — Bot token from @BotFather
//! - `TELEGRAM_CHAT_ID`   — Target chat ID (numeric or `@channelname`)
//! - `UPS_NAME`           — UPS device name as registered in NUT (e.g. `karch`)
//! - `HOST_NAME`          — Hostname identifier for multi-machine setups (default: system hostname)
//! - `NUT_HOST`           — NUT server host:port (default: 127.0.0.1:3493)
//!
//! ## Config File Example (config.toml)
//! ```toml
//! telegram_bot_token = "123456789:ABCdefGhIjKlMnOpQrStUvWxYz"
//! telegram_chat_id = "-1001234567890"
//! ups_name = "karch"
//! host_name = "office-pc"
//! nut_host = "127.0.0.1:3493"
//! ```

use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use log::{error, info, warn};
use rups::ConfigBuilder;
use rups::tokio::Connection;
use teloxide::prelude::*;
use teloxide_core::types::{ParseMode, Recipient};
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::sleep;

mod config;

// ── Power-state helpers ──────────────────────────────────────────────────────

/// Represents the current power state of the UPS as indicated by `ups.status`.
/// Represents the current power state of the UPS as indicated by `ups.status`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PowerState {
    /// Mains power is present and the UPS is not on battery.
    Mains,
    /// The UPS is running on battery.
    Battery,
    /// The state is indeterminate (e.g. `TRIL` = on trickle charge,
    /// or other unrecognised multi-character statuses).
    /// Contains the raw status string for logging/debugging.
    Unknown(String),
}

impl PowerState {
    /// Derive a [`PowerState`] from the raw `ups.status` value.
    ///
    /// NUT can return compound statuses such as:
    /// - `OL` — on mains
    /// - `OLFB` — on mains, battery fully charged
    /// - `OB` — on battery
    /// - `OBFD` — on battery, forced shutdown
    /// - `OBCHRG` — on battery, charging
    fn from_status(status: &str) -> Self {
        if status.starts_with("OL") {
            Self::Mains
        } else if status.starts_with("OB") {
            Self::Battery
        } else {
            Self::Unknown(status.to_string())
        }
    }
}

// ── Telegram helpers ─────────────────────────────────────────────────────────

/// Escape special characters for Telegram MarkdownV2 parse mode.
///
/// Telegram MarkdownV2 treats the following characters as special and requires
/// them to be escaped with a leading backslash:
/// `_`, `*`, `[`, `]`, `(`, `)`, `~`, `` ` ``, `>`, `#`, `+`, `-`, `=`, `|`,
/// `{`, `}`, `.`, `!`
fn escape_markdown_v2(text: &str) -> String {
    const SPECIALS: &[char] = &[
        '_', '*', '[', ']', '(', ')', '~', '`', '>', '#', '+', '-', '=', '|', '{', '}', '.', '!',
    ];
    SPECIALS.iter().fold(text.to_string(), |acc, &ch| {
        acc.replace(ch, &format!("\\{ch}"))
    })
}

/// Send a "power lost" notification to the Telegram channel.
async fn notify_power_lost(
    bot: &Bot,
    chat_id: Recipient,
    ups_name: &str,
    host_name: &str,
    status: &str,
) -> Result<()> {
    let ups_name_escaped = escape_markdown_v2(ups_name);
    let host_name_escaped = escape_markdown_v2(host_name);
    let status_escaped = escape_markdown_v2(status);

    let text = format!(
        "🚨 *Power Lost*\n\n\
         Host: `{host_name_escaped}`\n\
         UPS: `{ups_name_escaped}`\n\
         Status: `{status_escaped}`\n\
         {}\n\
         ⚡ {}",
        escape_markdown_v2("The UPS is now running on battery."),
        escape_markdown_v2("Check your systems!"),
    );

    bot.send_message(chat_id, text)
        .parse_mode(ParseMode::MarkdownV2)
        .await
        .context("Failed to send power-lost notification")?;

    Ok(())
}

/// Send a "power restored" notification to the Telegram channel.
async fn notify_power_restored(
    bot: &Bot,
    chat_id: Recipient,
    ups_name: &str,
    host_name: &str,
    status: &str,
) -> Result<()> {
    let ups_name_escaped = escape_markdown_v2(ups_name);
    let host_name_escaped = escape_markdown_v2(host_name);
    let status_escaped = escape_markdown_v2(status);

    let text = format!(
        "✅ *Power Restored*\n\n\
         Host: `{host_name_escaped}`\n\
         UPS: `{ups_name_escaped}`\n\
         Status: `{status_escaped}`\n\
         {}\n\
         {}",
        escape_markdown_v2("Mains power has been restored."),
        escape_markdown_v2("The UPS is back on line."),
    );

    bot.send_message(chat_id, text)
        .parse_mode(ParseMode::MarkdownV2)
        .await
        .context("Failed to send power-restored notification")?;

    Ok(())
}

/// Send an initial status report on daemon startup.
async fn notify_initial_status(
    bot: &Bot,
    chat_id: Recipient,
    ups_name: &str,
    host_name: &str,
    status: &str,
    state: &PowerState,
) -> Result<()> {
    let ups_name_escaped = escape_markdown_v2(ups_name);
    let host_name_escaped = escape_markdown_v2(host_name);
    let status_escaped = escape_markdown_v2(status);

    let (icon, description) = match state {
        PowerState::Mains => (
            "🟢",
            escape_markdown_v2("Mains power is present. UPS is on line."),
        ),
        PowerState::Battery => (
            "🔋",
            escape_markdown_v2("UPS is running on battery. Check power supply."),
        ),
        PowerState::Unknown(raw_status) => (
            "❓",
            escape_markdown_v2(&format!(
                "Status is indeterminate (raw: {}). Manual check recommended.",
                raw_status
            )),
        ),
    };

    let text = format!(
        "{icon} *Initial Status Report*\n\n\
         {}\n\
         Host: `{}`\n\
         UPS: `{}`\n\
         Status: `{}`\n\
         {}",
        escape_markdown_v2("Daemon started. Current UPS state:"),
        host_name_escaped,
        ups_name_escaped,
        status_escaped,
        description,
    );

    bot.send_message(chat_id.clone(), text)
        .parse_mode(ParseMode::MarkdownV2)
        .await
        .with_context(|| {
            format!(
                "Failed to send initial status notification to {:?}",
                chat_id
            )
        })?;

    Ok(())
}

// ── NUT connection helpers ───────────────────────────────────────────────────

/// Build a [`Config`] from the provided NUT host string.
/// Returns both the config and the resolved `host:port` string for logging.
fn build_nut_config(nut_host: &str) -> Result<(rups::Config, String)> {
    let host = nut_host.to_string();
    let port: u16 = 3493;

    // Parse host:port — if the user only provided a hostname, append the default port.
    let (host, port) = if host.contains(':') {
        let mut parts = host.splitn(2, ':');
        let h = parts.next().unwrap_or(&host);
        let p = parts
            .next()
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| anyhow::anyhow!("NUT_HOST has an invalid port: {host}"))?;
        (h.to_string(), p)
    } else {
        (host, port)
    };

    let config = ConfigBuilder::new()
        .with_host(
            (host.clone(), port)
                .try_into()
                .map_err(|e| anyhow::anyhow!("Invalid NUT host: {e}"))?,
        )
        .with_debug(false)
        .build();

    Ok((config, format!("{host}:{port}")))
}

/// Attempt to establish a connection to the NUT server.
/// Returns `Err` on failure; the caller should retry.
async fn connect_nut(config: &rups::Config) -> Result<Connection> {
    Connection::new(config)
        .await
        .context("Failed to connect to NUT server")
        .map_err(|e| anyhow::anyhow!(e))
}

/// Fetch the `ups.status` variable for the given UPS device.
async fn fetch_ups_status(conn: &mut Connection, ups_name: &str) -> Result<String> {
    let var = conn
        .get_var(ups_name, "ups.status")
        .await
        .context("Failed to read ups.status")?;
    Ok(var.value())
}

// ── Main daemon loop ─────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> Result<()> {
    // ── Parse CLI arguments ──────────────────────────────────────────────
    let cli = config::Cli::parse();

    // ── Initialise logging with timestamps ──────────────────────────────
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format(|buf, record| {
            use std::io::Write;
            let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
            writeln!(
                buf,
                "[{}] {} {}: {}",
                timestamp,
                record.level(),
                record.target(),
                record.args()
            )
        })
        .init();

    // ── Load configuration (env vars > config file > defaults) ───────────
    let app_config = config::Config::load(&cli)?;

    let chat_id: Recipient = config::parse_chat_id(&app_config.telegram_chat_id)
        .context("TELEGRAM_CHAT_ID must be a valid integer or @channelname")?;

    let (nut_config, nut_addr) = build_nut_config(&app_config.nut_host)?;
    let bot = Bot::new(&app_config.telegram_bot_token);

    info!(
        "nutup starting — UPS: {}, NUT: {}",
        app_config.ups_name, nut_addr
    );
    info!("Target Telegram chat: {}", chat_id);

    // ── Establish initial NUT connection & baseline ──────────────────────
    let mut conn = connect_nut(&nut_config)
        .await
        .context("Initial NUT connection failed")?;

    let initial_status = fetch_ups_status(&mut conn, &app_config.ups_name)
        .await
        .context("Failed to read initial ups.status")?;

    let mut prev_state = PowerState::from_status(&initial_status);
    info!(
        "Baseline state: UPS '{}' → ups.status = '{}' → {:?}",
        app_config.ups_name, initial_status, prev_state
    );

    // Send an initial status report so the channel has a reference point.
    if let Err(e) = notify_initial_status(
        &bot,
        chat_id.clone(),
        &app_config.ups_name,
        &app_config.host_name,
        &initial_status,
        &prev_state,
    )
    .await
    {
        error!("Could not send initial status report: {e:?}");
    }

    // ── Polling loop with graceful shutdown ──────────────────────────────

    // Set up signal handlers for SIGTERM and SIGINT.
    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;

    loop {
        tokio::select! {
            // Exit on received signal.
            _ = sigterm.recv() => {
                info!("Received SIGTERM — shutting down gracefully");
                break;
            }
            _ = sigint.recv() => {
                info!("Received SIGINT — shutting down gracefully");
                break;
            }

            // Poll the UPS.
            _ = sleep(Duration::from_secs(app_config.poll_interval_secs)) => {
                // Try to read the current status. If the connection is dead, attempt
                // to reconnect before proceeding.
                let status = match fetch_ups_status(&mut conn, &app_config.ups_name).await {
                    Ok(s) => s,
                    Err(e) => {
                        error!("Connection error reading ups.status: {e}");
                        // Attempt to re-establish the connection.
                        match connect_nut(&nut_config).await {
                            Ok(new_conn) => {
                                conn = new_conn;
                                info!("Reconnected to NUT server successfully.");
                                // Read initial status after reconnection.
                                match fetch_ups_status(&mut conn, &app_config.ups_name).await {
                                    Ok(s) => s,
                                    Err(e2) => {
                                        error!("Failed to read ups.status after reconnect: {e2}");
                                        continue;
                                    }
                                }
                            }
                            Err(e) => {
                                error!("Reconnection failed: {e}");
                                continue;
                            }
                        }
                    }
                };

                let current_state = PowerState::from_status(&status);

                // Log Unknown states with the raw status for debugging.
                if let PowerState::Unknown(ref raw) = current_state {
                    warn!(
                        "Unknown UPS status '{}' for UPS '{}' — raw value: {}",
                        status, app_config.ups_name, raw
                    );
                }

                // Log every poll for observability.
                info!(
                    "Poll: UPS '{}' status = '{}' → {:?}",
                    app_config.ups_name, status, current_state
                );

                // Detect state transitions and dispatch alerts.
                match (prev_state, current_state.clone()) {
                    (PowerState::Mains, PowerState::Battery) => {
                        info!("⚡ Transition: Mains → Battery — dispatching alert");
                        if let Err(e) = notify_power_lost(&bot, chat_id.clone(), &app_config.ups_name, &app_config.host_name, &status).await {
                            error!("Failed to send power-lost notification: {e}");
                        }
                    }
                    (PowerState::Battery, PowerState::Mains) => {
                        info!("✅ Transition: Battery → Mains — dispatching alert");
                        if let Err(e) =
                            notify_power_restored(&bot, chat_id.clone(), &app_config.ups_name, &app_config.host_name, &status).await
                        {
                            error!("Failed to send power-restored notification: {e}");
                        }
                    }
                    _ => {
                        // No transition of interest (e.g. OB → OB, OL → OL, or
                        // transitions through Unknown states).
                    }
                }

                prev_state = current_state;
            }
        }
    }

    // Gracefully close the NUT connection before exiting.
    if let Err(e) = conn.close().await {
        error!("Error closing NUT connection: {e}");
    } else {
        info!("NUT connection closed gracefully");
    }

    Ok(())
}

// ── Unit Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── escape_markdown_v2 tests ───────────────────────────────────────

    #[test]
    fn test_escape_markdown_v2_no_special_chars() {
        assert_eq!(escape_markdown_v2("Hello World"), "Hello World");
    }

    #[test]
    fn test_escape_markdown_v2_empty_string() {
        assert_eq!(escape_markdown_v2(""), "");
    }

    #[test]
    fn test_escape_markdown_v2_all_special_chars() {
        let input = "_ * [ ] ( ) ~ ` > # + - = | { } . !";
        let output = escape_markdown_v2(input);
        for ch in [
            '_', '*', '[', ']', '(', ')', '~', '`', '>', '#', '+', '-', '=', '|', '{', '}', '.',
            '!',
        ] {
            assert!(
                output.contains(&format!("\\{ch}")),
                "Expected escaped '{ch}' in output: {output}"
            );
        }
    }

    #[test]
    fn test_escape_markdown_v2_partial() {
        assert_eq!(escape_markdown_v2("hello_world"), "hello\\_world");
        assert_eq!(escape_markdown_v2("[link](url)"), "\\[link\\]\\(url\\)");
    }

    #[test]
    fn test_escape_markdown_v2_already_escaped() {
        // Already escaped backslashes should not be double-escaped
        // (the function is simple and doesn't handle pre-escaping)
        let input = r"\*already escaped\*";
        let output = escape_markdown_v2(input);
        assert_eq!(output, r"\\*already escaped\\*");
    }

    // ── PowerState::from_status tests ──────────────────────────────────

    #[test]
    fn test_from_status_ol() {
        assert_eq!(PowerState::from_status("OL"), PowerState::Mains);
    }

    #[test]
    fn test_from_status_ob() {
        assert_eq!(PowerState::from_status("OB"), PowerState::Battery);
    }

    #[test]
    fn test_from_status_olfb() {
        // On line, battery fully charged — still mains
        assert_eq!(PowerState::from_status("OLFB"), PowerState::Mains);
    }

    #[test]
    fn test_from_status_obchrg() {
        // On battery, charging — still battery
        assert_eq!(PowerState::from_status("OBCHRG"), PowerState::Battery);
    }

    #[test]
    fn test_from_status_obfd() {
        // On battery, forced shutdown — still battery
        assert_eq!(PowerState::from_status("OBFD"), PowerState::Battery);
    }

    #[test]
    fn test_from_status_tril() {
        // Trickle charge — unknown
        assert_eq!(
            PowerState::from_status("TRIL"),
            PowerState::Unknown("TRIL".to_string())
        );
    }

    #[test]
    fn test_from_status_unknown_prefix() {
        assert_eq!(
            PowerState::from_status("CHRG"),
            PowerState::Unknown("CHRG".to_string())
        );
        assert_eq!(
            PowerState::from_status("DISCHRG"),
            PowerState::Unknown("DISCHRG".to_string())
        );
    }
}
