# nutup

A production-ready Rust daemon that monitors a local [Network UPS Tools (NUT)](https://networkupstools.org/) instance and dispatches Telegram notifications when power state transitions occur.

## Features

- **Real-time monitoring** — Polls `ups.status` every 5 seconds via the local `upsd` daemon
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

### 3. Configure environment variables

Create `/etc/default/nutup`:

```ini
TELEGRAM_BOT_TOKEN=123456789:ABCdefGhIjKlMnOpQrStUvWxYz
TELEGRAM_CHAT_ID=-1001234567890
UPS_NAME=karch
NUT_HOST=127.0.0.1:3493       # optional — defaults to 127.0.0.1:3493
```

Secure the file:

```bash
sudo chmod 600 /etc/default/nutup
sudo chown root:root /etc/default/nutup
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

## Configuration

### Required Environment Variables

| Variable | Description | Example |
|---|---|---|
| `TELEGRAM_BOT_TOKEN` | Bot token from @BotFather | `123456789:ABCdefGhIjKlMnOpQrStUvWxYz` |
| `TELEGRAM_CHAT_ID` | Target chat ID (numeric or `@channelname`) | `-1001234567890` or `@mychannel` |
| `UPS_NAME` | UPS device name as registered in NUT | `karch` |

### Optional Environment Variables

| Variable | Description | Default |
|---|---|---|
| `NUT_HOST` | NUT server host:port | `127.0.0.1:3493` |
| `RUST_LOG` | Log level (`info`, `debug`, `warn`, `error`) | `info` |

## Telegram Messages

### 🚨 Power Lost

```
🚨 *Power Lost*

UPS: `karch`
Status: `OB`
The UPS is now running on battery.
⚡ Check your systems!
```

### ✅ Power Restored

```
✅ *Power Restored*

UPS: `karch`
Status: `OL`
Mains power has been restored.
The UPS is back on line.
```

### 🟢 Initial Status Report

```
🟢 *Initial Status Report*

Daemon started. Current UPS state:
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

```bash
TELEGRAM_BOT_TOKEN=... TELEGRAM_CHAT_ID=... UPS_NAME=karch cargo run
```

### Project Structure

```
nutup/
├── Cargo.toml              # Dependencies and build config
├── Cargo.lock              # Reproducible builds
├── README.md               # This file
├── .gitignore
├── nutup.service           # systemd unit file
└── src/
    └── main.rs             # Daemon implementation + unit tests
```

## License

MIT
