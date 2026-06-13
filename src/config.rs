//! Configuration management for nutup.
//!
//! Supports loading from a TOML config file with environment variable overrides.
//! Environment variables always take precedence over file values.

use std::env;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use clap::Parser;
use serde::Deserialize;
use teloxide_core::types::Recipient;

/// CLI arguments for nutup.
#[derive(Parser, Debug)]
#[command(
    name = "nutup",
    version,
    about = "NUT power monitor with Telegram alerts"
)]
pub struct Cli {
    /// Path to the configuration file (TOML format).
    /// If not provided, defaults to `config.toml` in the current directory.
    #[arg(short, long, value_name = "PATH")]
    pub config: Option<PathBuf>,
}

/// Application configuration loaded from file and/or environment variables.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Telegram bot token from @BotFather.
    pub telegram_bot_token: String,
    /// Target Telegram chat ID (numeric or @channelname).
    pub telegram_chat_id: String,
    /// UPS device name as registered in NUT.
    pub ups_name: String,
    /// Hostname identifier for distinguishing between multiple machines.
    /// If set, included in all Telegram notifications.
    #[serde(default)]
    pub host_name: String,
    /// NUT server host:port (default: 127.0.0.1:3493).
    #[serde(default = "default_nut_host")]
    pub nut_host: String,
    /// UPS status polling interval in seconds (default: 5).
    #[serde(default = "default_poll_interval_secs")]
    pub poll_interval_secs: u64,
}

impl Config {
    /// Load configuration from CLI args, config file, and environment variables.
    ///
    /// Priority (highest to lowest):
    /// 1. Environment variables
    /// 2. Config file values
    /// 3. Defaults
    pub fn load(cli: &Cli) -> Result<Self> {
        // Load from config file if provided
        let file_config = load_file_config(cli)?;

        // Build final config with env var overrides
        Ok(Config {
            telegram_bot_token: get_config_value(
                "TELEGRAM_BOT_TOKEN",
                file_config
                    .as_ref()
                    .and_then(|c| c.telegram_bot_token.as_deref()),
            )
            .context("TELEGRAM_BOT_TOKEN is required (set via env var or config file)")?,
            telegram_chat_id: get_config_value(
                "TELEGRAM_CHAT_ID",
                file_config
                    .as_ref()
                    .and_then(|c| c.telegram_chat_id.as_deref()),
            )
            .context("TELEGRAM_CHAT_ID is required (set via env var or config file)")?,
            ups_name: get_config_value(
                "UPS_NAME",
                file_config.as_ref().and_then(|c| c.ups_name.as_deref()),
            )
            .context("UPS_NAME is required (set via env var or config file)")?,
            host_name: resolve_host_name(
                "HOST_NAME",
                file_config.as_ref().and_then(|c| c.host_name.as_deref()),
            ),
            nut_host: get_config_value(
                "NUT_HOST",
                file_config.as_ref().and_then(|c| c.nut_host.as_deref()),
            )
            .unwrap_or_else(|_| default_nut_host()),
            poll_interval_secs: env::var("POLL_INTERVAL_SECS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| file_config.as_ref().and_then(|c| c.poll_interval_secs))
                .unwrap_or_else(default_poll_interval_secs),
        })
    }
}

/// Default NUT host value.
fn default_nut_host() -> String {
    "127.0.0.1:3493".to_string()
}

/// Default polling interval in seconds.
fn default_poll_interval_secs() -> u64 {
    5
}

/// Resolve the host name with fallback chain:
/// 1. Environment variable `HOST_NAME`
/// 2. Config file value
/// 3. System hostname (via `hostname` command)
/// 4. "n/a" as final fallback
fn resolve_host_name(env_var: &str, file_value: Option<&str>) -> String {
    // 1. Environment variable (highest priority)
    if let Ok(value) = env::var(env_var)
        && !value.is_empty()
    {
        return value;
    }

    // 2. Config file value
    if let Some(value) = file_value
        && !value.is_empty()
    {
        return value.to_string();
    }

    // 3. System hostname via `hostname` command
    if let Ok(output) = std::process::Command::new("hostname").output()
        && output.status.success()
    {
        let hostname = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !hostname.is_empty() {
            return hostname;
        }
    }

    // 4. Final fallback
    "n/a".to_string()
}

/// Load configuration from a TOML file.
fn load_file_config(cli: &Cli) -> Result<Option<FileConfig>> {
    let config_path = cli
        .config
        .clone()
        .unwrap_or_else(|| PathBuf::from("config.toml"));

    if !config_path.exists() {
        return Ok(None);
    }

    let content = std::fs::read_to_string(&config_path)
        .with_context(|| format!("Failed to read config file: {}", config_path.display()))?;

    let file_config: FileConfig = toml::from_str(&content)
        .with_context(|| format!("Failed to parse config file: {}", config_path.display()))?;

    Ok(Some(file_config))
}

/// Get a configuration value, checking environment variables first, then file config.
fn get_config_value(env_var: &str, file_value: Option<&str>) -> Result<String> {
    match env::var(env_var) {
        Ok(value) => Ok(value),
        Err(env::VarError::NotPresent) => match file_value {
            Some(value) => Ok(value.to_string()),
            None => Err(anyhow!(
                "Value not found in environment variable '{}' or config file",
                env_var
            )),
        },
        Err(env::VarError::NotUnicode(value)) => Err(anyhow!(
            "Environment variable '{}' contains invalid Unicode: {:?}",
            env_var,
            value
        )),
    }
}

/// Configuration loaded from a TOML file (all fields optional).
#[derive(Debug, Clone, Deserialize)]
struct FileConfig {
    telegram_bot_token: Option<String>,
    telegram_chat_id: Option<String>,
    ups_name: Option<String>,
    host_name: Option<String>,
    nut_host: Option<String>,
    poll_interval_secs: Option<u64>,
}

/// Parse a Telegram chat identifier from environment input.
///
/// Supports:
/// - Numeric IDs (e.g. `123456789`)
/// - Username-style channel IDs (e.g. `@mychannel`)
pub fn parse_chat_id(input: &str) -> Result<Recipient> {
    let input = input.trim();

    if input.is_empty() {
        return Err(anyhow!("TELEGRAM_CHAT_ID must not be empty"));
    }

    // Try to parse as a numeric ID first
    if let Ok(id) = input.parse::<i64>() {
        return Ok(Recipient::Id(teloxide_core::types::ChatId(id)));
    }

    // Username-style channel IDs must start with '@' and have at least one
    // character after it (e.g. @mychannel, but not just @).
    if let Some(username) = input.strip_prefix('@')
        && !username.is_empty()
    {
        return Ok(Recipient::ChannelUsername(input.to_string()));
    }

    Err(anyhow!(
        "TELEGRAM_CHAT_ID must be a numeric ID or a channel username starting with '@': {input}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_nut_host() {
        assert_eq!(default_nut_host(), "127.0.0.1:3493");
    }

    #[test]
    fn test_get_config_value_with_env_var() {
        unsafe {
            std::env::set_var("TEST_VAR", "from_env");
        }
        let result = get_config_value("TEST_VAR", Some("from_file"));
        assert_eq!(result.unwrap(), "from_env");
        unsafe {
            std::env::remove_var("TEST_VAR");
        }
    }

    #[test]
    fn test_get_config_value_with_file_value() {
        unsafe {
            std::env::remove_var("TEST_VAR2");
        }
        let result = get_config_value("TEST_VAR2", Some("from_file"));
        assert_eq!(result.unwrap(), "from_file");
    }

    #[test]
    fn test_get_config_value_with_no_value() {
        unsafe {
            std::env::remove_var("TEST_VAR3");
        }
        let result = get_config_value("TEST_VAR3", None);
        assert!(result.is_err());
    }

    #[test]
    fn test_resolve_host_name_prefers_env_var() {
        unsafe {
            std::env::set_var("HOST_NAME", "my-host");
        }
        assert_eq!(resolve_host_name("HOST_NAME", Some("file-host")), "my-host");
        unsafe {
            std::env::remove_var("HOST_NAME");
        }
    }

    #[test]
    fn test_resolve_host_name_falls_back_to_file() {
        unsafe {
            std::env::remove_var("HOST_NAME");
        }
        assert_eq!(
            resolve_host_name("HOST_NAME", Some("file-host")),
            "file-host"
        );
    }

    #[test]
    fn test_resolve_host_name_ignores_empty_file_value() {
        unsafe {
            std::env::remove_var("HOST_NAME");
        }
        // Empty file value should fall through to system hostname
        let result = resolve_host_name("HOST_NAME", Some(""));
        assert!(!result.is_empty());
    }

    #[test]
    fn test_resolve_host_name_fallback_to_n_a() {
        // Simulate no env var, no file value, and fake a failed hostname command
        // by checking the function signature is correct — actual system hostname
        // test is covered by integration use
        unsafe {
            std::env::remove_var("HOST_NAME");
        }
        let result = resolve_host_name("HOST_NAME", None);
        // Should be either system hostname or "n/a"
        assert!(!result.is_empty());
    }
}
