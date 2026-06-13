# nutup

A production-ready Rust daemon that monitors a local [Network UPS Tools (NUT)](https://networkupstools.org/) instance and dispatches Telegram notifications when power state transitions occur.

## Features

- **Real-time monitoring** — Polls `ups.status` every 5 seconds (configurable) via the local `upsd` daemon
- **State-aware alerts** — Sends distinct notifications only on power state transitions:
  - 🚨 **Power Lost**: Mains → Battery
  - ✅ **Power Restored**: Battery → Mains
  - 🟢 **Initial Status Report**: Sent on every daemon startup
- **Resilient** — Auto-reconnects on NUT connection drops with exponential back-off
- **Fault-tolerant** — No panics in the polling loop; all errors logged to stderr/journald
- **Secure** — Bot token never logged; runs as unprivileged user via systemd hardening

## Architecture

```
┌──────────────┐     TCP:3493      ┌──────────────┐     HTTPS     ┌─────────────┐
│   APC UPS    │ ────────────────► │   upsd       │ ────────────► │  Telegram   │
│  (USB/Local) │                   │  (NUT Server)│               │   Bot API   │
└──────────────┘                   └──────────────┘               └─────────────┘
                                              ▲
                                              │
                                      ┌───────────────┐
                                      │    nutup      │
                                      │  (this daemon)│
                                      └───────────────┘
```

## Prerequisites

- Linux system with `nut-server` installed and a UPS configured
- Rust toolchain (edition 2024, stable)
- A Telegram bot (created via @BotFather)
- (Optional) A TOML config file for persistent settings

## Configuration

nutup supports two configuration methods:

1. **Environment variables** — Highest priority, ideal for systemd/CI
2. **TOML config file** — Persistent settings, ideal for local development

Environment variables always take precedence over config file values.

### Config File (Recommended for local use)

Copy `config.toml.example` to `config.toml` and edit:

```bash
cp config.toml.example config.toml
```

Edit `config.toml`:

```toml
# Required
telegram_bot_token = "123456789:ABCdefGhIjKlMnOpQrStUvWxYz"
telegram_chat_id = "-1001234567890"
ups_name = "karch"

# Optional (with defaults)
host_name = "office-pc"        # auto-detected from system hostname if omitted
nut_host = "127.0.0.1:3493"
poll_interval_secs = 5
```

Specify a custom config path via CLI:

```bash
./nutup --config /path/to/config.toml
```

### Environment Variables (Recommended for systemd)

Create `/etc/default/nutup`:

```ini
TELEGRAM_BOT_TOKEN=123456789:ABCdefGhIjKlMnOpQrStUvWxYz
TELEGRAM_CHAT_ID=-1001234567890
UPS_NAME=karch
HOST_NAME=office-pc            # optional — auto-detected from system if omitted
NUT_HOST=127.0.0.1:3493
POLL_INTERVAL_SECS=5
```

### Configuration Options

#### Required

| Option | Env Var | Config Key | Description |
|---|---|---|---|
| `TELEGRAM_BOT_TOKEN` | `TELEGRAM_BOT_TOKEN` | `telegram_bot_token` | Bot token from @BotFather |
| `TELEGRAM_CHAT_ID` | `TELEGRAM_CHAT_ID` | `telegram_chat_id` | Target chat ID (numeric or `@channelname`) |
| `UPS_NAME` | `UPS_NAME` | `ups_name` | UPS device name as registered in NUT |

#### Optional

| Option | Env Var | Config Key | Default | Description |
|---|---|---|---|---|
| `HOST_NAME` | `HOST_NAME` | `host_name` | System hostname | Hostname identifier for distinguishing between multiple machines |
| `NUT_HOST` | `NUT_HOST` | `nut_host` | `127.0.0.1:3493` | NUT server host:port |
| `POLL_INTERVAL_SECS` | `POLL_INTERVAL_SECS` | `poll_interval_secs` | `5` | Polling interval in seconds |

### Priority

When the same option is set in both places, environment variables take precedence:

```
Environment Variables > Config File > Defaults
```

## Installation

### 1. Build the binary

```bash
cargo build --release
sudo cp target/release/nutup /usr/local/bin/nutup
```

### 2. Create a dedicated user (optional but recommended)

```bash
sudo useradd --system --no-create-home --shell /usr/sbin/nologin nutup
```

### 3. Configure the daemon

Choose one of these methods:

**Option A: Environment variables** (recommended for systemd)

Create `/etc/default/nutup`:

```ini
TELEGRAM_BOT_TOKEN=123456789:ABCdefGhIjKlMnOpQrStUvWxYz
TELEGRAM_CHAT_ID=-1001234567890
UPS_NAME=karch
HOST_NAME=office-pc           # optional — defaults to system hostname
NUT_HOST=127.0.0.1:3493       # optional — defaults to 127.0.0.1:3493
POLL_INTERVAL_SECS=5          # optional — defaults to 5
```

Secure the file:

```bash
sudo chmod 600 /etc/default/nutup
sudo chown root:root /etc/default/nutup
```

**Option B: Config file** (recommended for local development)

Copy and edit the example config:

```bash
cp config.toml.example config.toml
# Edit config.toml with your values
```

Run with custom config path:

```bash
./nutup --config /path/to/config.toml
```

### 4. Install the systemd service

```bash
sudo cp nutup.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now nutup
```

### 5. Verify

```bash
sudo systemctl status nutup
sudo journalctl -u nutup --follow
```

## Telegram Messages

### 🚨 Power Lost

```
🚨 *Power Lost*

Host: `office-pc`
UPS: `karch`
Status: `OB`
The UPS is now running on battery.
⚡ Check your systems!
```

### ✅ Power Restored

```
✅ *Power Restored*

Host: `office-pc`
UPS: `karch`
Status: `OL`
Mains power has been restored.
The UPS is back on line.
```

### 🟢 Initial Status Report

```
🟢 *Initial Status Report*

Daemon started. Current UPS state:
Host: `office-pc`
UPS: `karch`
Status: `OLFB`
Mains power is present — UPS is on line.
```

## Power State Detection

The daemon classifies `ups.status` values into three categories:

| Status Prefix | Classification | Examples |
|---|---|---|
| `OL*` | **Mains** | `OL`, `OLFB` (on line, battery full) |
| `OB*` | **Battery** | `OB`, `OBCHRG` (on battery, charging) |
| Other | **Unknown** | `TRIL`, `CHRG`, `DISCHRG` |

Only `OL→OB` and `OB→OL` transitions trigger Telegram alerts.

## Development

### Run tests

```bash
cargo test
cargo clippy
```

### Run locally (for debugging)

**Using environment variables:**

```bash
TELEGRAM_BOT_TOKEN=... TELEGRAM_CHAT_ID=... UPS_NAME=karch cargo run
```

**Using config file:**

```bash
cargo run -- --config config.toml
```

### Project Structure

```
nutup/
├── Cargo.toml              # Dependencies and build config
├── Cargo.lock              # Reproducible builds
├── README.md               # This file
├── config.toml.example     # Sample configuration file
├── LICENSE
├── .gitignore
├── nutup.service           # systemd unit file
└── src/
    ├── main.rs             # Daemon implementation + unit tests
    └── config.rs           # Configuration loading logic
```

## License

MIT
