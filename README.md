# alpaca-trader-rs

[![CI](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/ci.yml)
[![Release](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/release.yml/badge.svg)](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/release.yml)
[![Security audit](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/security.yml/badge.svg)](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/security.yml)
[![codecov](https://codecov.io/gh/arunkumar-mourougappane/alpaca-trader-rs/branch/main/graph/badge.svg)](https://codecov.io/gh/arunkumar-mourougappane/alpaca-trader-rs)
[![Crates.io](https://img.shields.io/crates/v/alpaca-trader-rs.svg)](https://crates.io/crates/alpaca-trader-rs)
![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

An Alpaca Markets trading toolkit for Rust — ships as both an **integratable library** and a **standalone TUI trading app**.

- **Library** (`alpaca_trader_rs` crate): typed async REST client, shared domain types, and WebSocket streaming primitives.
- **App** (`alpaca-trader` binary): full interactive terminal dashboard with live account data, positions, orders, watchlist management, and order entry.

---

## Contents

- [Features](#features)
- [Installing](#installing)
- [Credentials](#credentials)
- [Running](#running)
- [Key Bindings](#key-bindings)
- [Library Usage](#library-usage)
- [Crate Structure](#crate-structure)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [Licensing](#licensing)

---

## Features

### TUI App

| Feature | |
|---|---|
| Account panel — equity, buying power, cash, long/short market value | ✅ |
| Account panel — Day P&L, Open P&L, day-trade count (X/3), PDT flag | ✅ |
| Equity chart with crosshair (keyboard + mouse) and range toggle (1D/1W/1M/YTD) | ✅ |
| Watchlist panel — Volume, Change%, live search | ✅ |
| Positions panel — totals footer, column sorting, position detail modal | ✅ |
| Orders panel — Open/Filled/Cancelled sub-tabs, column sorting, symbol filter | ✅ |
| Order Entry modal — Side, Type (Market/Limit/Stop/Stop-Limit/Trailing Stop), TIF, Extended Hours | ✅ |
| Bracket orders — take-profit and stop-loss legs on Market/Limit orders | ✅ |
| Watchlist price alerts — above/below threshold, status flash + terminal bell, persisted to disk | ✅ |
| Symbol Detail / Position Detail modal — OHLCV, intraday chart, crosshair, asset flags, watchlist toggle, news headlines | ✅ |
| Global symbol search (Ctrl-F / `/`) | ✅ |
| In-app Preferences modal (`P`) — App, UI, Stream, Notifications, Safety, Proxy, and Credentials sections | ✅ |
| Configurable chart marker style (braille / dot / block / bar / half-block) | ✅ |
| Stream status indicator — loading / reconnecting (with attempt count) / offline per stream | ✅ |
| Help and About overlays | ✅ |
| Mouse — row selection, double-click to open detail, click outside to dismiss | ✅ |
| Runtime colour theme switching (`T`) | ✅ |
| Header market-session state (PRE-MARKET / OPEN / AFTER-HOURS / CLOSED) | ✅ |
| Instant redraw on terminal resize | ✅ |

### Library

| Feature | |
|---|---|
| Typed async REST client (`AlpacaClient`) | ✅ |
| WebSocket market data + account/trade streaming | ✅ |
| Live order submission and cancellation, single-order lookup | ✅ |
| Multi-day historical OHLCV bars (paginated) | ✅ |
| Watchlist add / remove / replace, asset lookup | ✅ |

### Infrastructure

| Feature | |
|---|---|
| Paper / Live switching (`--paper` / `--live`) | ✅ |
| `--dry-run` mode — simulate orders without sending to Alpaca | ✅ |
| OS-native keychain credential storage | ✅ |
| Interactive first-run credential prompt | ✅ |
| `.env` loading in debug builds; release builds use env vars / keychain / prompt only | ✅ |
| Persistent user preferences (TOML config file) | ✅ |
| Windows, macOS, and Linux support | ✅ |
| GitHub Actions CI, security audit, Codecov, release builds | ✅ |
| 1254 tests (unit + integration) | ✅ |

---

## Installing

**From crates.io (recommended):**

```bash
cargo install alpaca-trader-rs
```

Installs the `alpaca-trader` binary to `~/.cargo/bin/`. Requires Rust 1.88+.

**Pre-compiled binaries:** Download from the [Releases page](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases).

**From source:**

```bash
git clone https://github.com/arunkumar-mourougappane/alpaca-trader-rs
cd alpaca-trader-rs
cargo build --release
# binary at: target/release/alpaca-trader
```

---

## Credentials

Credentials are resolved in priority order (highest wins):

| Priority | Source | When to use |
|---|---|---|
| 1 | `ALPACA_API_KEY` + `ALPACA_API_SECRET` | CI, Docker, systemd |
| 2 | `LIVE_ALPACA_KEY`/`SECRET` or `PAPER_ALPACA_KEY`/`SECRET` | Developer `.env` file |
| 3 | OS-native keychain | Desktop — saved once on first run |
| 4 | Interactive TTY prompt | No credentials found yet |

**First run:** Just run the app — it prompts and saves to the OS keychain automatically.

**`.env` file:**

```bash
cp .env.example .env   # fill in your keys
```

**Environment variables (CI):**

```bash
export ALPACA_API_KEY=your-key-id
export ALPACA_API_SECRET=your-secret-key
```

```bash
alpaca-trader --reset paper   # remove paper keychain entries
alpaca-trader --reset live    # remove live keychain entries
```

> Full credential setup guide: [docs/credentials-setup.md](docs/credentials-setup.md)

---

## Running

```bash
alpaca-trader           # live trading (real money — default)
alpaca-trader --paper   # paper trading (simulated funds)
alpaca-trader --dry-run # simulate order submissions, no real orders sent
```

### Logging

Logs go to a daily-rotating file (never the terminal, which the TUI owns). By default that is the platform log directory (`~/Library/Logs/alpaca-trader/` on macOS, `~/.local/share/alpaca-trader/logs/` on Linux). To choose the file, level or format:

```bash
alpaca-trader --log-file ~/alpaca.log --log-level debug --log-format json
```

| Flag | Config key (`[app]`) | Values |
|------|----------------------|--------|
| `--log-file PATH` | `log_file` | Written as `PATH.YYYY-MM-DD`, rotated daily, **last 5 files kept**. `~` is expanded in the config file. |
| `--log-level LEVEL` | `log_level` | `error`, `warn`, `info`, `debug`. `warn`/`error` apply to every crate; `info`/`debug` apply to the app's own crates. Unset: `RUST_LOG`, else the built-in default. |
| `--log-format FORMAT` | `log_format` | `text` (default) or `json` (one object per line). |

Command-line flags override the config file, and an explicit level overrides `RUST_LOG`.

### Shell completions

`alpaca-trader completions <SHELL>` prints a completion script to stdout (bash, zsh, fish, powershell and elvish are supported). It completes flags and their values (`--paper`, `--log-level debug|info|…`, `--reset paper|live`, `--log-file` paths) and the `completions` subcommand itself. It needs no credentials or config.

| Shell | Install |
|-------|---------|
| bash | `alpaca-trader completions bash > ~/.local/share/bash-completion/completions/alpaca-trader` (needs `bash-completion` v2), or add `source <(alpaca-trader completions bash)` to `~/.bashrc` |
| zsh | `mkdir -p ~/.zsh/completions && alpaca-trader completions zsh > ~/.zsh/completions/_alpaca-trader`, then in `~/.zshrc` before `compinit`: `fpath=(~/.zsh/completions $fpath)` |
| fish | `alpaca-trader completions fish > ~/.config/fish/completions/alpaca-trader.fish` |
| PowerShell | add `alpaca-trader completions powershell \| Out-String \| Invoke-Expression` to your `$PROFILE` |

Open a new shell afterwards. Regenerate the script after upgrading, since new flags only appear in a fresh one.

The header badge shows **[PAPER]** in cyan or **[LIVE]** in red at all times.

```bash
alpaca-trader --reset paper   # remove paper keychain entries
alpaca-trader --reset live    # remove live keychain entries
```

> If installed from source, use `./run.sh --paper` / `./run.sh` instead.

---

## Key Bindings

| Key | Action |
|-----|--------|
| `1`–`4` / `Tab` / `Shift-Tab` | Switch panels |
| `j`/`k` · `↑`/`↓` · `gg`/`G` | Navigate · jump first/last |
| `Enter` | Open symbol / position detail |
| `o` | New order · `c` Copy symbol / Cancel order · `a`/`d` Add/remove from watchlist · `I`/`E` Import/export watchlist symbols |
| `/` · `Ctrl-F` | Search (watchlist filter on Watchlist tab; global search on all others) |
| `s` / `S` | Cycle sort column / toggle direction (Positions & Orders) |
| `f` | Symbol filter (Orders panel) |
| `A` / `Shift-C` | Set price alert · clear all alerts (Watchlist panel) |
| `←`/`→` · `p` | Chart crosshair · cycle range 1D/1W/1M/YTD (Account panel) |
| `r` · `T` · `P` · `?` / `A` | Refresh · theme · Preferences · Help/About (`A` outside Watchlist) |
| `Esc` | Dismiss modal / clear filter |
| `q` / `Ctrl-C` | Quit |

**Mouse:** click to select · double-click to open detail · click outside modal to dismiss.

> Full keyboard/mouse interaction spec: [docs/ui-mockups.md](docs/ui-mockups.md)

---

## Library Usage

Add to your `Cargo.toml`:

```toml
[dependencies]
alpaca-trader-rs = "0.6"
tokio = { version = "1", features = ["full"] }
```

Quick example — fetch account info:

```rust
use alpaca_trader_rs::{client::AlpacaClient, config::AlpacaConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let client = AlpacaClient::new(AlpacaConfig::from_env()?);
    let account = client.get_account().await?;
    println!("Equity: ${} | Buying power: ${}", account.equity, account.buying_power);
    Ok(())
}
```

> Full API reference, order placement, and watchlist examples: [docs/library.md](docs/library.md)

---

## Crate Structure

```
src/
├── lib.rs / main.rs      # Library root + binary entry point
├── client.rs             # AlpacaClient — all REST methods
├── types.rs              # Shared domain types (serde)
├── app.rs / update.rs    # TEA Model state + event → state reducer
├── input/                # Per-panel keyboard handlers
├── handlers/             # crossterm event stream + REST polling tasks
└── ui/                   # render(frame, app) + per-panel renderers + theme
```

> Architecture deep-dive: [docs/architecture.md](docs/architecture.md)

---

## Documentation

| Document | Description |
|---|---|
| [docs/library.md](docs/library.md) | Full library API reference and usage examples |
| [docs/architecture.md](docs/architecture.md) | System design, library/app boundary, data flow, crate choices |
| [docs/credentials-setup.md](docs/credentials-setup.md) | Obtaining and configuring Alpaca API keys |
| [docs/ui-mockups.md](docs/ui-mockups.md) | ASCII mockups and full keyboard/mouse interaction spec |
| [docs/api-research.md](docs/api-research.md) | REST endpoint shapes and live test results |
| [docs/testing.md](docs/testing.md) | Testing strategy, mock patterns, test case inventory |
| [docs/licensing.md](docs/licensing.md) | License overview and contribution terms |

---

## Contributing

Contributions are welcome! See [CONTRIBUTING.md](CONTRIBUTING.md) for development guidelines and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for community standards.

---

## Licensing

Licensed under the [MIT License](LICENSE).

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you shall be licensed under the MIT License, without any additional terms or conditions.

