# Release Notes — v1.0.0

**Release date:** 2026-12-01
**MSRV:** Rust 1.88+ (unchanged)
**Previous release:** [v0.9.0](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v0.9.0)

---

## Overview

v1.0.0 is the **first stable release**. It has two halves.

**The terminal app** gains four features:

1. **Multiple watchlists** — `[` and `]` switch between the account's lists
2. **A trade history tab** (`5`) with realised P&L per trade, filters and CSV export
3. **Pre-flight order checks** — symbol format, pattern-day-trader risk and market-order buying power
4. **A full-size equity chart** (`e` on the Account tab) with 1D to 1Y ranges

It also adds CSV position snapshots, uses a single TLS stack (no OpenSSL), and retries requests that fail with HTTP 429 or 5xx.

**The library** is hardened for 1.0 and its API changes substantially:

1. **Typed errors** — `error::Error` instead of `anyhow::Error`, with the HTTP status checked on every endpoint
2. **Retry with backoff and jitter**
3. **Decimal money** — amounts are `rust_decimal::Decimal`, not `String`
4. **Typed IDs** — `OrderId`, `WatchlistId` and `AssetId`
5. **A `tui` Cargo feature**, on by default, so the library builds without `ratatui`, `crossterm` and `clap`
6. **A selectable market-data feed** — IEX, SIP or crypto

**Take this release if** you use the app and want any of the features above. **If you depend on `alpaca-trader-rs` as a library, this release is breaking:** read *Library API Changes* and *Upgrade Notes* before updating.

---

## New Features

### Multiple watchlists — #241 (closes #235)

The poller used to load only the first watchlist. `[` and `]` now cycle through all of them (wrapping), and add, remove, import, export and alerts act on the list on screen. The last list is remembered in `config.toml` (`last_watchlist_id`).

### Trade history tab — #244 (closes #236)

`5` lists closed orders as trades, newest first, loaded 500 at a time and followed back through history. Realised P&L is derived first in, first out per symbol (longs and shorts); a trade that closes part of a position shows the P&L of that part. `/` filters by symbol, `d` by date range, `r` reloads, and `X` exports the rows on screen to `trades_<timestamp>.csv`.

Alpaca reports no P&L per order, so this is derived and has limits: only the orders loaded are matched (up to 10,000), so a sell whose opening buy is older shows no P&L; splits, transfers and fees are not included. See [docs/cli.md](docs/cli.md).

### Pre-flight order checks — #248 (closes #237)

- A malformed symbol is rejected before anything is sent. Tickers, class shares (`BRK.B`) and crypto pairs (`BTC/USD`) pass.
- A **warning box** asks for confirmation (`Enter` submits anyway, `Esc` goes back) when an order would probably complete a same-day round trip on an account near the pattern-day-trader limit, or when a market buy's estimated total exceeds buying power.
- When a check cannot run (market clock not loaded, buying power missing, no recent price) the submit status says so instead of silently assuming.

### Full-size equity chart — #249 (closes #238)

`e` on the Account tab opens a large equity curve. `h`/`l`, `←`/`→` or `<`/`>` switch between 1D, 1W, 1M, 3M and 1Y; each change refetches that range. It shows the period return in dollars and percent and marks the high and low. The small chart on the Account tab and its `p` key are unchanged.

### CSV position snapshots — #233 (closes #105)

`X` on the Positions tab writes a timestamped CSV, with amounts exactly as Alpaca returned them. `[export] csv_snapshot_on_exit` takes one when the app quits; `csv_snapshot_dir` chooses the folder.

### Market-data feed — #250

`[stream] data_feed` in `config.toml`, or the Stream section of the Preferences editor (`P`), selects `iex` (default), `sip` (needs a market-data subscription) or `crypto`. It applies on the next start or account switch. `crypto` changes the stream only; the stock REST endpoints take no feed parameter.

---

## Bug Fixes

- **`"bars": null` from the data API** — an empty bars response decoded as an error; it is now an empty list (#245, closes #242).
- **Other collections that arrive as `null`** — watchlist assets, news, portfolio history, and the positions, orders, watchlists and snapshots responses (#246).
- **`get_intraday_bars` stopped at 400 bars** — it now follows `next_page_token` (#247, closes #243).
- **A failed portfolio-history request read "parse failed: EOF"** — it now reports the HTTP status (#249).
- **`cancel_order` reported success for any status**, hiding "order is not cancelable" — it now returns the error (#250).
- **Unreadable buying power was treated as `$0.00`**, rejecting every limit order — that check is now skipped, with a notice (#248).

---

## Library API Changes

**Breaking.** These public items changed and can break code that depends on the `alpaca-trader-rs` crate.

| Item | Change |
|---|---|
| Every `AlpacaClient` method | returns `error::Result<T>` (`Result<T, error::Error>`) instead of `anyhow::Result<T>`; `?` still converts it into `anyhow::Error` |
| `error::Error` | new, `#[non_exhaustive]`: `Auth`, `RateLimited { retry_after }`, `Api { status, message }`, `Network`, `Decode { endpoint, source }`, `Config` |
| HTTP status | checked before decoding on every endpoint (a 401, 404, 422 or 5xx used to surface as a parse failure) |
| `AlpacaClient::with_retry_policy`, `retry::RetryPolicy` | new; 429 and 5xx retried, 3 attempts by default; a `POST` only on 429 |
| `AccountInfo`, `Position`, `Order`, `OrderRequest`, `TakeProfitLeg`, `StopLossLeg` | money fields `String` → `Decimal`; `last_equity`, `short_market_value`, `portfolio_value` are `Option<Decimal>` |
| `Order::id`, `Watchlist::id`, `WatchlistSummary::id`, `Asset::id` | `String` → `OrderId`, `WatchlistId`, `WatchlistId`, `AssetId` |
| `get_order`, `cancel_order` | take an `OrderId`; the watchlist methods take a `WatchlistId` |
| `commands::Command` | `SubmitOrder` carries `Decimal`s; `CancelOrder` and the watchlist commands carry typed IDs; new variants `FetchTradeHistory`, `FetchEquityChart` |
| `events::Event` | new variants `TradeHistoryLoaded`, `TradeHistoryFailed`, `EquityChartLoaded`, `EquityChartFailed`; `Input` and `Mouse` need the `tui` feature |
| `config::AlpacaConfig` | new public field `data_feed`; struct literals must set it (`data_feed: DataFeed::Iex`) |
| `prefs::StreamSection`, `prefs::ExportSection` | new field `data_feed`; new section |
| `PortfolioHistory` | new field `timestamp` |
| `tui` feature | `clipboard`, `completions`, `Event::Input`, `Event::Mouse` and `ChartMarker::to_ratatui` are only available with it (on by default) |
| `cancel_order` | returns an error when Alpaca refuses the cancel |

Additions: `error::{Error, Result}`, `retry::RetryPolicy`, `config::DataFeed`, `types::{Decimal, OrderId, WatchlistId, AssetId, round_cents, format_cents, fixture_uuid}`, `trades` (FIFO trade matching and filters), `AlpacaClient::{get_closed_orders, with_retry_policy}`. The data types gain `PartialEq` and `Serialize`; `OrderSide`, `OrderType` and `TimeInForce` are `Copy`.

Amounts are read exactly and written back with the scale Alpaca used (`"107.00"` stays `"107.00"`). A value that is not a number, or an ID that is not a UUID, now fails to decode. `Decimal`'s own `{:.2}` truncates (`0.999` prints `0.99`); use `types::format_cents`. Market-data prices (quotes, bars, snapshots) stay `f64`. See [docs/library.md](docs/library.md).

---

## Dependencies

Added: `thiserror` 2, `rust_decimal` 1 and `uuid` 1 (`rust_decimal_macros` for tests). `ratatui`, `crossterm`, `clap`, `clap_complete`, `rpassword`, `arboard` and `keyring` are now optional, behind `tui`.

The WebSocket streams moved from `native-tls` to `rustls`, and `reqwest`'s unused default features were dropped (#234, closes #141): the lockfile loses 18 packages, including `native-tls`, `openssl` and `openssl-sys`. `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` still apply.

---

## Tests

**1910 tests total** (1435 in v0.9.0), all passing:

| Scope | Count |
|---|---|
| Library (`src/lib.rs`) | 415 |
| App (`src/main.rs`) | 1437 |
| HTTP integration (`tests/client_tests.rs`) | 33 |
| Payload round-trips (`tests/payload_roundtrip.rs`) | 21 |
| Proxy environment (`tests/proxy_env_tests.rs`) | 1 |
| Doc-tests | 3 |

The payload fixtures in `tests/fixtures` are modelled on Alpaca's documented examples, not captured from a live account. Counts are from a local run on macOS; CI also runs Linux and Windows, and builds and tests the library with `--no-default-features`.

---

## Upgrade Notes

**App users**

- `config.toml` is read unchanged. The new keys, `[stream] data_feed` and the `[export]` section, are optional.
- New keys: `5` (History tab), `e` (equity chart, Account tab), `[` / `]` (watchlists), `/` and `d` (History filters). `/` on the History tab filters it instead of opening the global symbol search; `X` exports on both Positions and History.
- Requests that fail with 429 or 5xx are retried up to three times, so a brief outage no longer shows as an error on every poll.
- A failed trade-history load is not retried automatically; press `r`.

**Library users**

- Replace `anyhow::Result` returns from client calls with `error::Result`, or keep `?` into `anyhow`.
- Build amounts with `dec!(150.10)` or `"150.10".parse()`, and format them with `types::format_cents`.
- Pass `OrderId` / `WatchlistId` values (`order.id`, `wl.id`) where strings were passed.
- Add `data_feed: DataFeed::Iex` to `AlpacaConfig` literals.
- To drop the terminal crates: `alpaca-trader-rs = { version = "1.0", default-features = false }`.

---

## Getting Started

```bash
git clone https://github.com/arunkumar-mourougappane/alpaca-trader-rs
cd alpaca-trader-rs

./run.sh --paper   # paper trading (recommended for first run)
./run.sh           # live trading
```

See [README.md](README.md) for full setup and
[docs/credentials-setup.md](docs/credentials-setup.md) for API key setup.
