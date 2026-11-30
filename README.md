# alpaca-trader-rs

[![CI](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/ci.yml)
[![Release](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/release.yml/badge.svg)](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/release.yml)
[![Security audit](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/security.yml/badge.svg)](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/actions/workflows/security.yml)
[![codecov](https://codecov.io/gh/arunkumar-mourougappane/alpaca-trader-rs/branch/main/graph/badge.svg)](https://codecov.io/gh/arunkumar-mourougappane/alpaca-trader-rs)
[![Crates.io](https://img.shields.io/crates/v/alpaca-trader-rs.svg)](https://crates.io/crates/alpaca-trader-rs)
![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

A terminal trading app for [Alpaca Markets](https://alpaca.markets) (`alpaca-trader`), and the Rust library it is built on (`alpaca_trader_rs`: an async REST client, domain types and WebSocket streaming). Runs on Linux, macOS and Windows.

> **Live mode uses real money and is the default.** Start with `--paper`.

## Install

```bash
cargo install alpaca-trader-rs      # needs Rust 1.88+; installs `alpaca-trader`
```

Or download a pre-built binary from the [Releases page](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases), or build from source:

```bash
git clone https://github.com/arunkumar-mourougappane/alpaca-trader-rs
cd alpaca-trader-rs
cargo build --release               # binary: target/release/alpaca-trader
```

## Set up credentials

Create API keys in your Alpaca dashboard (paper and live accounts have separate keys), then either:

- **Just run the app.** On first run it asks for the key and secret and offers to save them in your OS keychain.
- **Or set environment variables**, which take priority over the keychain:

  ```bash
  export ALPACA_API_KEY=your-key-id          # used for whichever account you run
  export ALPACA_API_SECRET=your-secret-key
  # or one pair per account: PAPER_ALPACA_KEY / PAPER_ALPACA_SECRET, LIVE_ALPACA_KEY / LIVE_ALPACA_SECRET
  ```

  From a source checkout, `./run.sh` also loads a `.env` file: `cp .env.example .env` and fill it in.

To forget saved keys: `alpaca-trader --reset paper` (or `live`). More detail: [docs/credentials-setup.md](docs/credentials-setup.md).

## Run

```bash
alpaca-trader --paper     # paper trading (simulated funds)
alpaca-trader             # live trading (real money)
alpaca-trader --dry-run   # real data, but orders are only simulated
```

From a source checkout, `./run.sh --paper` or `./run.sh` does the same (and loads `.env`). The header shows **[PAPER]** or **[LIVE]** at all times. Logging options and the other flags are in [docs/cli.md](docs/cli.md).

### Keys

| Key | Action |
|---|---|
| `?` | Help: every key binding |
| `1`–`4` or `Tab` | Switch panels (Account, Watchlist, Positions, Orders) |
| `j` / `k`, `Enter` | Move, open the detail view |
| `o` | New order |
| `r` / `P` / `W` | Refresh / preferences / switch paper ↔ live |
| `q` | Quit |

The full list, with mouse behaviour, is in [docs/ui-mockups.md](docs/ui-mockups.md).

### Shell completions

`alpaca-trader completions <bash|zsh|fish|powershell|elvish>` prints a completion script. Install steps for each shell are in [docs/cli.md](docs/cli.md#shell-completions).

## Use as a library

```bash
cargo add alpaca-trader-rs anyhow
cargo add tokio --features full
```

```rust
use alpaca_trader_rs::{
    client::AlpacaClient,
    config::{AlpacaConfig, AlpacaEnv},
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Reads PAPER_ALPACA_ENDPOINT, PAPER_ALPACA_KEY and PAPER_ALPACA_SECRET.
    let config = AlpacaConfig::from_env(AlpacaEnv::Paper)?;
    let client = AlpacaClient::new(config);
    let account = client.get_account().await?;
    println!("Equity: ${} | Buying power: ${}", account.equity, account.buying_power);
    Ok(())
}
```

More examples (orders, watchlists, streaming): [docs/library.md](docs/library.md).

## Documentation

| Document | Description |
|---|---|
| [docs/cli.md](docs/cli.md) | Command-line options, config file, logging, shell completions |
| [docs/credentials-setup.md](docs/credentials-setup.md) | Getting and configuring Alpaca API keys |
| [docs/ui-mockups.md](docs/ui-mockups.md) | Screens, key bindings and mouse behaviour |
| [docs/library.md](docs/library.md) | Library API reference and examples |
| [docs/architecture.md](docs/architecture.md) | Design, library/app boundary, data flow |
| [CHANGELOG.md](CHANGELOG.md) · [ROADMAP.md](ROADMAP.md) | What changed, what is planned |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

[MIT](LICENSE).
