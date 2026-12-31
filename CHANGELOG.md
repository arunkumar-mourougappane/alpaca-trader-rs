# Changelog

All notable changes to this project will be documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).
This project does not use semantic versioning — releases are tagged by date.

---

## [1.6.0] — 2026-12-31

The library can list assets.

### Added

- **Asset list** (#296) — `AlpacaClient::list_assets` reads every asset matching an optional status and asset class in one unpaginated call, so callers should cache it. Without an asset class the list holds crypto as well as US equities.

---

## [1.5.0] — 2026-12-29

The library can read the market calendar.

### Added

- **Market calendar** (#293) — `AlpacaClient::get_calendar` lists the trading days in a range with their open and close times, as `types::CalendarDay`. Half days show their early close; weekends and holidays are absent.

---

## [1.4.0] — 2026-12-29

An order lookup by symbol can be bounded by submit time.

### Added

- **Orders by symbol after a time** (#290) — `AlpacaClient::get_orders_for_symbols_after` reads only orders submitted after an RFC 3339 time, so a lookup need not grow with the account's history. Do not take the bound from a bracket's entry: its stop-loss leg is submitted slightly earlier and would be left out.

---

## [1.3.1] — 2026-12-29

A packaging release with no code changes: there is no Intel Mac binary any more.

### Removed

- **Intel Mac binary** (#288) — releases no longer attach `alpaca-trader-x86_64-apple-darwin.tar.gz`. Apple Silicon is unaffected. On an Intel Mac, build from source.

[1.6.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v1.5.0...v1.6.0
[1.5.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v1.3.1...v1.4.0
[1.3.1]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v1.3.0...v1.3.1

---

## [1.3.0] — 2026-12-29

Market sessions and displayed times now follow US Eastern time, status messages no longer block one another, and the library can fetch orders by symbol. **Building now needs Rust 1.89**, and `MarketClock::market_state` gives different answers; read *Changed* before upgrading.

### Added

- **Orders by symbol** (#285, #286) — `AlpacaClient::get_orders_for_symbols` reads every order with a status for the given symbols. With `"all"` it finds a bracket order's `held` stop-loss leg, which `"open"` leaves out, without reading the whole order history.
- **`MarketClock::accepts_extended_hours`** (#284) — true in pre-market, after-hours and the overnight session (8 PM to 4 AM ET on nights that lead into a trading day).
- **Extended-hours GTC limit orders** (#284) — order entry accepts them; it required DAY before.

### Changed

- **Minimum Rust version is 1.89**, was 1.88 (#279). `uuid` 1.27 and later require it.
- **`MarketClock::market_state` follows Eastern wall-clock times** (#284) — pre-market is 4:00 AM to the open and after-hours 4:00–8:00 PM (1:00–5:00 PM on early-close days), on the scheduled NYSE calendar. It was worked out from the time left until the next open. An unscheduled closure still reads as after-hours that evening.
- **`jiff` is a new dependency** (#283, #284), with its time zone database built in. The library needs it even with `default-features = false`.
- **Times in the app are US Eastern** (#283, #284) — the header clock and date, the "Updated" time, the Orders submission time (column now "Sent ET"), the History dates (column now "Date ET") and the equity chart labels.

### Fixed

- **Wrong market session** (#284) — 4:00 to 5:30 AM ET showed as after-hours, and early-close days and holidays were wrong. Order entry also refused extended-hours orders overnight.
- **The header showed local time under an "ET" label** (#273, #283), and the Orders tab showed unlabelled UTC.
- **History and equity chart dates used the machine's time zone** (#284), so an evening fill could be dated to another day, in the History tab and its CSV export.
- **"Loading…" never cleared and held back every later message** (#272, #282).
- **An error could stay in the footer and hide later messages** (#282) — it now makes way, after the usual display time, when a newer message arrives, and a repeated one is not queued twice. The end of a manual refresh does not replace it.
- **A failed clock poll was silent** (#284), leaving a stale session label on screen. It is now reported and logged.

### Security

- **`serde_json` updated to 1.0.157** (#279) for RUSTSEC-2026-0649, -0650 and -0659. This changes `Cargo.lock`, so library users should run `cargo update -p serde_json` in their own project.

### Dependencies

- `serde` 1.0.230 (1.0.229 was yanked), `uuid` 1.30.0, `thiserror` 2.0.24, `chrono` 0.4.46 and `hyper-util` 0.1.22 in `Cargo.lock` (#274–#281).

### Internal

- Test modules moved to the end of `config.rs` and `types.rs` for Clippy 1.101 (#279).
- The session time rules are in a new `market_hours` module, hidden from the documentation (#284).

[1.3.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v1.2.0...v1.3.0

---

## [1.2.0] — 2026-12-05

A reliability release: the account stream now works on paper, requests and stream connections can no longer hang, and order listing returns everything. The library gains order lookup by your own ID and adjusted historical bars. **Several behaviours change for library users**; read *Changed (library API)* before upgrading.

### Added

- **`client_order_id`** (#259, #266) — `OrderRequest::client_order_id`, `Order::client_order_id` and `AlpacaClient::get_order_by_client_order_id`, so a submission that failed without an answer can be checked before it is sent again.
- **Adjusted historical bars** (#262, #270) — `AlpacaClient::get_historical_bars_adjusted` takes `types::Adjustment` values: `Raw`, `Split`, `Dividend`, `SpinOff` and `All`. `get_historical_bars` still returns raw prices.
- **Request timeouts** (#258, #265) — `client::Timeouts` (10s to connect, 30s per request by default) and `AlpacaClient::with_timeouts`.

### Fixed

- **Paper trade updates were dropped** (#256, #263) — the paper endpoint sends them as binary frames, which were ignored, so the stream showed as connected and reported nothing.
- **A rejected login looked like success** (#257, #264) — the account stream now requires an `authorized` reply and a `listening` acknowledgement.
- **Streams could stall for ever** (#264, #266) — each attempt on either stream now has 30 seconds to connect and log in, and a socket that closes during the handshake is a failure.
- **`reconnect_max_attempts` counted a whole session** (#264, #266) — a good connection now resets the retry count and backoff, so the limit applies to consecutive failures. A server that accepts the login and drops at once is therefore retried indefinitely, at the base backoff.
- **REST requests could hang** (#258, #265) — there was no timeout, so the retry policy never ran.
- **A refused order read as "authentication failed"** (#260, #267) — only HTTP 401 is an authentication error now.
- **Orders beyond the first 100 were silently missing** (#261, #269) — `get_orders` reads every page. The Orders panel shows every open order and the 100 newest closed ones, rather than the 100 newest of any status.

### Changed (library API)

- `types::Order` and `types::OrderRequest` have a new public field, `client_order_id`. A struct literal that lists every field no longer compiles; `OrderRequest` literals ending in `..Default::default()` are unaffected.
- HTTP 403 is `Error::Api { status: 403, .. }`, no longer `Error::Auth`.
- An expired time limit is the new `Error::Timeout`, not `Error::Network`. It counts as transient.
- A `GET` that times out is retried under the `RetryPolicy`, so with the defaults a stalled call takes about 90 seconds to fail. `POST`, `PUT` and `DELETE` are not retried after a timeout.
- `get_orders` returns every matching order, which for `"closed"` or `"all"` can take many requests, and returns the new `Error::Incomplete` rather than a partial list.

### Internal

- The log pruning test no longer fails at random on Linux (#268).

[1.2.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v1.1.0...v1.2.0

---

## [1.1.0] — 2026-12-05

A small library release: `Order` now carries the price of a resting stop. The terminal app is unchanged.

### Added

- **`Order::stop_price`** (#253, #254) — the price a resting `stop` or `stop_limit` order triggers at, as `Option<Decimal>`. Alpaca always sent it; `Order` used to drop it, so a stop's price could be placed with `OrderRequest::stop_price` but not read back. It is `None` for other order types, and for `null`, an empty string or a missing key. It keeps the scale Alpaca sent (`"96.00"`), and a value that is not a number is an `error::Error::Decode`.

### Changed (library API)

- `types::Order` has a new public field, `stop_price`. Reading orders is unaffected. Code that builds an `Order` with a struct literal must set it (`stop_price: None`). `Order` is a response type that callers receive more than construct, which is why this ships in a minor release rather than waiting for 2.0; making the response types `#[non_exhaustive]` would stop this recurring but is itself a breaking change.

[1.1.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v1.0.0...v1.1.0

---

## [1.0.0] — 2026-12-01

The first stable release. The terminal app gains **multiple watchlists**, a **trade history tab with realised P&L**, **pre-flight order checks** and a **full-size equity chart**. The library is hardened for 1.0 (#239, #240): typed errors, retries, decimal money, typed IDs and a `tui` feature. These library changes are **breaking for crates that depend on `alpaca-trader-rs`**; read *Changed (library API)* below before upgrading.

### Added

- **Multiple watchlists** (#241, closes #235) — `[` and `]` cycle through the account's watchlists; the add, remove, import, export and alert actions follow the one on screen. The last list is remembered in `config.toml` (`last_watchlist_id`).
- **Trade history tab** (#244, closes #236) — `5` shows closed orders as trades, newest first, loaded 500 at a time (`GET /orders?status=closed`, followed by `until`). Realised P&L is derived first in, first out per symbol, for longs and shorts; a trade that closes part of a position shows the P&L of that part. `/` filters by symbol, `d` by date range (`YYYY-MM-DD..YYYY-MM-DD`), `X` exports the rows on screen to `trades_<timestamp>.csv`. P&L is limited to the orders loaded: an opening buy older than the 10,000 newest is not seen, and splits and fees are not included (see `docs/cli.md`).
- **Pre-flight order checks** (#248, closes #237) — a malformed symbol is rejected before anything is sent. A warning box asks for confirmation when an order would probably complete a same-day round trip on an account near the pattern-day-trader limit, or when a market buy's estimated total exceeds buying power. When a check cannot run (no clock, no buying power, no price) the submit status says so instead of silently assuming.
- **Full-size equity chart** (#249, closes #238) — `e` on the Account tab opens a large equity curve with 1D / 1W / 1M / 3M / 1Y ranges (`h`/`l`, `←`/`→` or `<`/`>`), period return in dollars and percent, and high and low markers.
- **CSV position snapshots** (#233, closes #105) — `X` on the Positions tab writes the positions to a timestamped CSV, with amounts exactly as Alpaca returned them. `[export] csv_snapshot_on_exit` takes one when the app quits; `csv_snapshot_dir` chooses where.

- **Typed errors** — `error::Error` (`Auth`, `RateLimited { retry_after }`, `Api { status, message }`, `Network`, `Decode { endpoint, source }`, `Config`), with `status()` and `is_transient()`. It is `#[non_exhaustive]`.
- **Retry with backoff and jitter** — requests answered with 429 or 5xx are retried, three attempts by default, honouring `Retry-After` (capped at `max_delay`). A `POST` is retried on 429 only, so an order cannot be submitted twice by a retried 5xx. Configure with `AlpacaClient::with_retry_policy(retry::RetryPolicy)`; `RetryPolicy::none()` makes a single attempt. The WebSocket reconnect sleep is jittered too.
- **Market-data feed** — `config::DataFeed` (`Iex`, `Sip`, `Crypto`), set with `AlpacaConfig::with_data_feed`, `[stream] data_feed` in `config.toml` or the Preferences editor. The market stream and the `feed` parameter of the snapshot and bars calls follow it.
- **`tui` Cargo feature** (on by default) — `ratatui`, `crossterm`, `clap`, `clap_complete`, `rpassword`, `arboard` and `keyring` are only built with it. `cargo build --no-default-features` builds the library alone; CI checks it.
- **Money is `Decimal`** (#240) — the amounts Alpaca sends as strings are `rust_decimal::Decimal` instead of `String`: on `AccountInfo`, `Position`, `Order`, `OrderRequest` and its bracket legs. They are read exactly, keep their scale on the way back out (`"107.00"` stays `"107.00"`, so the CSV export still writes amounts exactly as Alpaca returned them) and are sent as JSON strings. Fields Alpaca may omit are `Option<Decimal>`. An amount that does not parse is an `error::Error::Decode` instead of a silent zero in the UI. Market-data prices stay `f64`. `types::format_cents` and `round_cents` round properly; `Decimal`'s own `{:.2}` truncates.
- **Typed IDs** (#240) — `types::OrderId`, `WatchlistId` and `AssetId`, newtypes over `uuid::Uuid`, so an order ID cannot be passed where a watchlist ID belongs. They serialise as the plain UUID string.
- **Payload fixtures** — `tests/fixtures` holds payloads shaped like Alpaca's documented responses, and `tests/payload_roundtrip.rs` checks that every modelled field survives a decode and encode unchanged.

### Fixed

- **`"bars": null` from the data API** (#245, closes #242) — an empty bars response decoded as an error. It is now an empty list, so `get_intraday_bars` no longer fails between UTC midnight and the first IEX bar.
- **Other lists and maps that arrive as `null`** (#246) — watchlist assets, news, portfolio history, and the top-level positions, orders, watchlists and snapshots responses are treated the same way.
- **`get_intraday_bars` stopped at 400 bars** (#247, closes #243) — it now follows `next_page_token`, so a busy symbol's day is complete.
- **A failed portfolio-history request showed "parse failed: EOF"** — it now reports the HTTP status.
- **Unreadable buying power was treated as `$0.00`**, which rejected every limit order. It now skips that check and says so.

### Changed

- **One TLS stack** (#234, closes #141) — the WebSocket streams use `rustls` like REST, so the build has no OpenSSL, and `reqwest`'s unused default features are dropped. The lockfile loses 18 packages. `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` still apply.
- **Retries** — requests answered with 429 or 5xx are retried (see *Retry with backoff and jitter* above), so a brief outage no longer shows up as an error on every poll.

### Changed (library API)

- The money fields of `AccountInfo`, `Position`, `Order`, `TakeProfitLeg`, `StopLossLeg` and `OrderRequest` changed from `String` to `Decimal` (or `Option<Decimal>`). `AccountInfo::last_equity` and `short_market_value` are now `Option<Decimal>` rather than a possibly empty `String`. `Command::SubmitOrder` carries `Decimal`s too.
- `Order::id`, `Watchlist::id`, `WatchlistSummary::id` and `Asset::id` are `OrderId`, `WatchlistId` and `AssetId`. `AlpacaClient::get_order` and `cancel_order` take an `OrderId`; `get_watchlist`, `add_to_watchlist`, `remove_from_watchlist` and `replace_watchlist` take a `WatchlistId`. `Command::CancelOrder` and the watchlist commands carry the typed IDs.
- An ID that is not a UUID, or an amount that is not a number, now fails to decode.
- The data types gain `PartialEq` and `Serialize`; `OrderSide`, `OrderType` and `TimeInForce` are `Copy`; `AlpacaConfig` is `PartialEq`.
- Every `AlpacaClient` method returns `error::Result<T>` (`Result<T, error::Error>`) instead of `anyhow::Result<T>`. `AlpacaClient::with_proxy` returns it too. `Error` implements `std::error::Error`, so `?` still converts it into `anyhow::Error`.
- Every endpoint checks the HTTP status before decoding. A 401, 404, 422 or 5xx used to surface as a parse failure on most endpoints.
- `AlpacaClient::cancel_order` now returns an error when Alpaca refuses the cancel (for example 422 "order is not cancelable"). It used to return `Ok(())` for any status.
- `config::AlpacaConfig` has a new public field `data_feed`, so code that builds it with a struct literal must set it (`data_feed: DataFeed::Iex`, or `Default::default()`).
- With `default-features = false`, `events::Event::Input` and `Event::Mouse`, `prefs::ChartMarker::to_ratatui` and the `clipboard` and `completions` modules are not available.

[1.0.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.9.0...v1.0.0

---

## [0.9.0] — 2026-11-29

Feature release. You can now switch between the paper and live accounts without restarting, read news in the detail modal, bulk-import and export watchlist symbols, choose the log file/level/format, generate shell completions, and run behind an HTTP or SOCKS5 proxy. It also fixes the account panel not populating against the LIVE API and ships a security refresh of the dependency tree.

**Library users:** a few public items changed — see *Changed (library API)* below.

### Added

- **Runtime paper ↔ live account switch** (#225, closes #89) — `W` opens a confirmation modal; on confirm the REST, command and WebSocket tasks restart for the other environment and all account data is reset (theme, price alerts and `--dry-run` carry over). Credentials come from the same env-var / keychain lookup as startup but are never prompted for, so the other account's credentials must already be stored; if they can't be loaded the current session keeps running and the error is shown in the status bar. Results still in flight from the old account are dropped.
- **News headlines in the symbol and position detail modals** (#226, closes #98) — up to 10 recent headlines from `GET /v1beta1/news`, shown as `▸ headline  (source, age)`. `j`/`k` scroll and `Enter` copies the article link. Fetched when the modal opens and cached per symbol for the session; a failed fetch is not cached, so reopening retries.
- **Watchlist bulk import and export** (#227, closes #100) — `I` opens an import dialog that takes comma-, space- or newline-separated symbols with a live new / duplicate / invalid tally; `Enter` adds them all in a single `PUT /watchlists/{id}`. `E` copies the watchlist as a comma-separated list to the clipboard (shown in the status bar if the clipboard is unavailable). Bracketed paste is now enabled so a pasted newline separates symbols instead of submitting.
- **`--log-file`, `--log-level` and `--log-format`** (#228, closes #103) with matching `log_file`, `log_level` and `log_format` keys under `[app]`. A custom log file is rotated daily (`<name>.YYYY-MM-DD`) keeping the last 5; `json` writes one object per line. Command-line values override the config file, and an explicit level overrides `RUST_LOG`. Without them logging behaves exactly as before.
- **`alpaca-trader completions <SHELL>`** (#229, closes #104) — prints a completion script for bash, zsh, fish, powershell or elvish. It needs no credentials or config. Installation steps are in `docs/cli.md`.
- **HTTP / SOCKS5 proxy support** (#214, #215, closes #90) — the proxy saved in preferences (or `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY`) is now applied to REST requests and tunnelled for both WebSocket streams via HTTP CONNECT or SOCKS5 (`socks5h://` for proxy-side DNS). An invalid proxy URL fails loudly rather than silently connecting directly. `https://` proxies are rejected for WebSockets.
- **Market status glyph and open/close countdown in the header** (#213, closes #99) — e.g. `● OPEN  closes in 2h 14m`, with a hollow `○` when closed.

### Fixed

- **Account panel never populated against LIVE** (#211) — `GET /v2/account` no longer returns `daytrade_count` or `pattern_day_trader`, which were required, so every poll failed with `missing field`. Both are now optional and render as `N/A` when absent.
- **`GET /account` HTTP errors lost their status code** (#211) — a 401/403 was reported as "parse failed". It now reports the status. REST poll failures are also written to the log file with their full error chain.
- **Proxy fields in Preferences rejected URLs** (#211) — the text-edit handler dropped letters, `:` and `/` outside the Credentials section. The Proxy section is now free text; numeric fields keep their digit filter.
- **Unit tests no longer touch the real OS keychain** (#216) — they previously read, overwrote and deleted the credentials the app stores, and on macOS could hang on a keychain prompt. Production behaviour is unchanged.

### Changed

- **Saved proxy settings now take effect** (#214, #215) — the proxy stored in preferences was previously ignored by REST and WebSockets; only the `HTTP_PROXY`/`HTTPS_PROXY` environment variables had any effect on REST. If you have a proxy saved, it will now be used.
- **Dependency refresh** (`Cargo.lock`) — direct dependencies bumped: `anyhow` 1.0.104 → 1.0.105 (#223), `arboard` 3.6.1 → 3.7.0 (#207), `clap` 4.6.7 → 4.6.10 (#221, #222), `hyper-util` 0.1.20 → 0.1.21 (#217), `rpassword` 7.5.4 → 7.5.5 (#219), `serde_json` 1.0.151 → 1.0.154 (#209), `tokio` 1.53.1 → 1.54.1 (#207, #210), `tokio-test` 0.4.5 → 0.4.6 (#203), `tokio-util` 0.7.19 → 0.7.20 (#205), `toml` 1.1.6 → 1.2.1 (#204, #220). The locked package count goes from 450 to 452.
- **New dependencies and features** (`Cargo.toml`) — `clap_complete` 4 (completions); `hyper-util` 0.1 with only the `client-proxy` feature (proxy matching); `reqwest` gains the `socks` feature (without it a SOCKS5 proxy builds but every request fails); `tracing-subscriber` gains `json`. The redundant `package.homepage` is removed, since it duplicated `package.repository`.
- **Changed (library API)** — these public items changed and may break code that depends on the `alpaca-trader-rs` crate:
  - `types::AccountInfo::daytrade_count` is now `Option<u32>` and `pattern_day_trader` is `Option<bool>`.
  - `logging::init()` is now `logging::init(&LogSettings)`; pass `&LogSettings::default()` for the old behaviour.
  - `events::Event` gained `Paste`, `NewsReceived` and `NewsFailed`, and `commands::Command` gained `FetchNews` and `ImportWatchlist`, so exhaustive `match`es need new arms.
  - `prefs::AppSection` gained `log_file`, `log_level` and `log_format`, so struct-literal construction needs them (or `..Default::default()`).
  - Additions: `AlpacaClient::with_proxy` and `get_news`, `AlpacaEnv::label`, `AppPrefs::load_quiet`, `types::{NewsArticle, NewsResponse}`, and the `proxy` and `completions` modules.

### Security

- **TLS and QUIC advisories cleared** (#207) — `cargo audit` reported 9 vulnerabilities in transitive dependencies reached through `reqwest`: `quinn-proto` 0.11.17 → 0.11.19 ([RUSTSEC-2026-0338](https://rustsec.org/advisories/RUSTSEC-2026-0338), -0340, -0343: remotely triggerable panics), `rustls` 0.23.45 → 0.23.46 (-0346, -0347, -0348, -0349: TLS secrets exposed via `Debug`, data sent after ECH rejection, unbounded Brotli certificate decompression, key-exchange downgrade via an unauthenticated ServerHello), `rustls-webpki` 0.103.15 → 0.103.16 (-0382: accepts distrusted intermediates) and `webpki-root-certs` 1.0.9 → 1.0.11 (-0383).
- **More advisories cleared** (#219) — `quinn-udp` 0.5.15 → 0.5.16 ([RUSTSEC-2026-0538](https://rustsec.org/advisories/RUSTSEC-2026-0538): receive loop can spin after a truncated datagram), `rustix` 1.1.4 → 1.1.6 (-0486: unsound xattr functions) and `url` 2.5.8 → 2.5.9 (-0592: stack overflow in `Url::origin()` on nested `blob:` URLs).
- **Yanked `clipboard-win` replaced** (#207) — 5.4.1 → 5.4.3, a Windows-only dependency of `arboard`.
- `cargo audit` now reports no vulnerabilities; the one remaining warning is the allowed "`chrono` is unmaintained" notice (RUSTSEC-2026-0543).

### Internal

- Line coverage raised to 97% (#212) and the proxy, client and header paths covered with real-traffic tests (#214, #215). The test count goes from 1254 to 1435.

[0.9.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.8.2...v0.9.0

---

## [0.8.2] — 2026-09-24

Maintenance release. There are **no source changes** since v0.8.1 — `src/` and `tests/` are byte-identical. This release ships a refreshed dependency tree that includes a security fix for a transitive `rustls` advisory, and consolidates the project's two license files into a single `LICENSE`.

### Security

- **`rustls` 0.23.44 → 0.23.45** (`Cargo.lock`) — fixes [RUSTSEC-2026-0285](https://rustsec.org/advisories/RUSTSEC-2026-0285) (medium, 5.3): TLS 1.3 handshake messages were incorrectly accepted across encryption level boundaries. `rustls` is a transitive dependency reached through `reqwest` (directly and via `hyper-rustls`, `tokio-rustls`, `rustls-platform-verifier`), so the fix is a lockfile bump with no `Cargo.toml` change. `cargo audit` reports no vulnerabilities again. (#201)

### Changed

- **Dependency refresh** (`Cargo.toml`, `Cargo.lock`) — direct dependencies bumped: `clap` 4.6.6 → 4.6.7 (#200), `dirs` 6.0.0 → 7.0.0 (#197), `reqwest` 0.13.4 → 0.13.5 (#198), `toml` 1.1.5 → 1.1.6 (#199). `base64` 0.23.1 enters the lockfile next to the existing 0.22.1 as a new `reqwest` dependency, taking the locked package count from 449 to 450. The `dirs` 7.0.0 major bump changes only `preference_dir` on Windows; this crate calls `home_dir`, `data_local_dir`, and `config_dir`, so config and log locations are unchanged on every platform.
- **Single `LICENSE` file** — `LICENSE-MIT` renamed to `LICENSE`, the conventional name GitHub, crates.io, and cargo packaging look for, and the redundant `LICENSE.md` pointer file removed. The text is the standard unmodified MIT License and `Cargo.toml` still declares `license = "MIT"`; links in `README.md`, `docs/licensing.md`, and `docs/architecture.md` updated to match.

[0.8.2]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.8.1...v0.8.2

---

## [0.8.1] — 2026-09-07

Maintenance release. There are **no source changes** since v0.8.0 — `src/` and `tests/` are byte-identical. This release exists to ship a refreshed dependency tree and a CI configuration fix. No new features, no behaviour changes, no API changes.

### Changed

- **Dependency refresh** (`Cargo.toml`, `Cargo.lock`) — direct dependencies bumped: `anyhow` 1.0.103 → 1.0.104, `clap` 4.6.1 → 4.6.6, `futures` 0.3.32 → 0.3.34, `serde` 1.0.228 → 1.0.229, `serde_json` 1.0.150 → 1.0.151, `tokio` 1.52.3 → 1.53.1, `tokio-tungstenite` 0.29.0 → 0.30.0, `tokio-util` 0.7.18 → 0.7.19, `toml` 1.1.2 → 1.1.5. 186 packages change version in `Cargo.lock` in total; the locked package count drops from 453 to 450. `tokio-tungstenite` is used only inside `src/stream/` and does not appear in any public signature, so its major bump is not a breaking change for library consumers.

### Internal

- **Dependabot no longer proposes MSRV bumps** (`.github/dependabot.yml`) — the `dtolnay/rust-toolchain` ignore rule added in #49 used `versions: ["*"]`, which is not honoured as a range for the `github-actions` ecosystem. Dependabot kept opening PRs that repointed the MSRV job at the action's placeholder branches for unreleased Rust versions, failing CI with `could not download nonexistent rust version` (most recently 1.120 in #191). Omitting `versions` ignores every update for that action, keeping the MSRV job pinned to 1.88. (#194)

[0.8.1]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.8.0...v0.8.1

---

## [0.8.0] — 2026-07-12

Adds bracket order support, extended order types (Stop / Stop-Limit / Trailing Stop / Extended Hours), watchlist price alerts with persistence, an in-app Preferences modal with keychain-backed Credentials management, a configurable chart marker style, and a three-state stream reconnect indicator. Fixes several zero-price display bugs during closed-market hours, switches to an MIT-only license, and changes `.env` loading to debug builds only. Test count grows from **800 → 1254**.

### Added

#### Orders
- **Bracket order support** (`src/app.rs`, `src/handlers/commands.rs`, `src/input/modal.rs`, `src/ui/modals.rs`, `src/input/validation.rs`) — order entry modal gains a Bracket checkbox (Market/Limit orders only) that submits entry + take-profit + stop-loss legs atomically via `order_class=bracket`; full directional price validation. (#160, closes #102)
- **Extended order types** (`src/app.rs`, `src/types.rs`, `src/commands.rs`) — Stop, Stop-Limit, and Trailing Stop (price or percent) order types, plus an Extended Hours flag, replacing the old binary Market/Limit toggle. (#155, closes #94)

#### Watchlist & Alerts
- **Price threshold alerts** (`src/app.rs`, `src/stream/`, `src/ui/watchlist.rs`, `src/input/watchlist.rs`) — set an above/below price threshold per watchlist symbol; a live quote crossing the threshold flashes the status bar and rings the terminal bell. (#156, #178, closes #101)
- **Alert persistence** (`src/prefs.rs`, `src/types.rs`) — alerts (including triggered state, so a restart doesn't re-fire an already-acknowledged breach) round-trip through the `[price_alerts]` section of `config.toml`, including symbols with dotted tickers (e.g. `BRK.B`). (#178)
- **`Shift-C` bulk-clear** (`src/input/watchlist.rs`) — clears all configured alerts at once, gated behind `confirm_watchlist_remove` with a confirmation modal. (#178)

#### Preferences
- **In-app Preferences modal** (`P` key) (`src/app.rs`, `src/ui/modals.rs`, `src/input/modal.rs`) — edit App, UI, Stream, Notifications, Safety, Proxy, and Credentials sections live; `Ctrl-S` saves and applies immediately. (#170, closes #169)
- **Credentials section** (`src/credentials.rs`) — manage live and paper Alpaca API key/secret pairs independently from within the app, writing to the OS keychain (macOS Keychain / Windows Credential Store / Linux keyutils). (#170)
- **Configurable chart marker style** (`src/prefs.rs`) — `chart_marker` preference (`braille` / `dot` / `block` / `bar` / `half_block`) applied to all chart widgets. (#168, closes #147)

#### Charts
- **Dynamic intraday chart labels** (`src/ui/account.rs`, `src/ui/modals.rs`) — the X-axis end label now reflects the time of the last received bar instead of a hardcoded `"16:00"`; Y-axis min/max price labels added so the price range is readable without the crosshair tooltip. (#161, closes #146)

#### Connectivity
- **Stream reconnect indicator** (`src/events.rs`, `src/stream/`, `src/ui/dashboard.rs`) — dashboard header differentiates initial loading, active reconnection (with attempt count), and permanent offline states per stream, instead of a single ambiguous warning badge. (#149, closes #76)

#### Library
- **`AlpacaClient::get_historical_bars`** (`src/client.rs`) — paginated multi-day historical OHLCV bars. (#176, closes #172)
- **`AlpacaClient::get_order`** (`src/client.rs`) — fetch a single order by ID for efficient fill polling. (#177, closes #173)
- **`AlpacaClient::get_asset`, `replace_watchlist`, `get_watchlist_by_name`** (`src/client.rs`) — additional REST client coverage. (#150)

### Changed
- **License: MIT-only** — dropped the Apache-2.0 dual-license option; `Cargo.toml`, `LICENSE.md`, `README.md`, `CONTRIBUTING.md`, and `docs/licensing.md` updated accordingly, `LICENSE-APACHE` removed. (#162)
- **`.env` loading is debug-build only** (`src/main.rs`) — `#[cfg(debug_assertions)]` replaces the `dev-env` feature flag, so `.env` loads transparently in `cargo build` without extra flags; release builds rely on environment variables, OS keychain, or the interactive prompt only. (#163)
- **Unified Symbol Detail / Position Detail modal layout** (`src/ui/modals.rs`) — both modals now share a single `render_detail_modal` implementation and layout, giving Position Detail feature parity with Symbol Detail (OHLCV row, crosshair, asset flags) and vice versa (position summary, open orders pane). (#171, closes #148)

### Fixed
- **Zero prices during closed-market hours** (`src/app.rs`, `src/ui/positions.rs`, `src/ui/modals.rs`) — watchlist, positions, equity chart, and symbol/position detail modals now filter out non-positive live quotes and fall back to the last known REST price instead of showing `$0.00` or a false equity cliff. (#178)
- **Windows double-input on key release** (`src/main.rs`) — Crossterm key-release events are now ignored, fixing duplicate keystrokes on Windows terminals. (#178)
- **Windows keychain prompt stdin hang** (`src/credentials.rs`) — `rpassword::read_password()` used uniformly (not split by `#[cfg(target_os = "windows")]`) for the non-echoed y/n keychain-save prompt. (#178)
- **Proxy config no longer erased on exit** (`src/prefs.rs`) — `to_toml_string()` now round-trips `[proxy]` `http`/`socks5`/`no_proxy` fields instead of emitting a hardcoded comment template that a later unconditional `write_to` call would silently overwrite.

[0.8.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.7.1...v0.8.0

---

## [0.7.1] — 2026-05-22

Patch release fixing TUI sluggishness during market hours. No new features or breaking changes.

### Fixed

- **Event queue drain before render** (`src/main.rs`) — the main loop previously called `terminal.draw()` on every single event, including every `MarketQuote` from the WebSocket stream. During market hours with many subscribed symbols, this caused continuous full re-renders that starved keyboard input. Added a non-blocking drain loop after processing the first event so all queued events are consumed in one pass before the next render. N quote events between frames now costs 1 render instead of N, keeping keyboard input responsive at high quote volumes. (Closes #143)

[0.7.1]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.7.0...v0.7.1

---

## [0.7.0] — 2026-05-21

Adds interactive chart crosshairs, a keyboard shortcut help overlay, global symbol search, equity-range toggling, column sorting, an orders symbol filter, position detail modal, double-click support, and PDT/day-trade account metrics. Extensive documentation overhaul covering architecture, UI mockups, account management design, and library reference. Test count grows from **541 → 800**.

### Added

#### Charts & Account Panel
- **Equity chart interactive crosshair** (`src/ui/account.rs`, `src/input/`) — keyboard (`←/h`, `→/l`) and mouse-click crosshair with a tooltip showing the date and portfolio value at the selected data point; `Esc` clears it.
- **Equity date-range toggle** (`src/ui/account.rs`, `src/prefs.rs`) — `p` cycles the equity chart between 1D / 1W / 1M / YTD ranges, each backed by a separate `GET /v2/account/portfolio/history` call.
- **Symbol detail intraday crosshair** (`src/ui/modals.rs`, `src/input/modal.rs`) — keyboard crosshair inside the Symbol Detail modal mirrors the Account panel crosshair pattern.
- **PDT flag and day-trade metrics** (`src/types.rs`, `src/ui/account.rs`) — `short_market_value`, `daytrade_count`, and the Pattern Day Trader flag are now fetched and displayed in the Account panel.

#### Navigation & Modals
- **Keyboard shortcut help overlay** (`src/ui/modals.rs`, `src/input/modal.rs`) — `?` opens a full-screen help modal listing all key bindings by section; any key closes it. (#91)
- **Global symbol search modal** (`src/app.rs`, `src/input/`) — `Ctrl-F` or `/` (from non-Watchlist tabs) opens a floating search input; `Enter` opens Symbol Detail for the typed ticker. (#95)
- **Position detail modal** (`src/app.rs`, `src/input/positions.rs`) — `Enter` on a Positions row opens a dedicated `PositionDetail` modal with an intraday chart and P&L summary; `o` launches Order Entry pre-filled with SELL. (#87)
- **Double-click to open detail** (`src/input/mouse.rs`) — double-clicking a list row opens the same detail modal as `Enter`; clicking outside an open modal dismisses it. (#92)

#### Orders
- **Symbol filter** (`src/input/orders.rs`, `src/app.rs`) — `f` activates an inline filter bar; type a ticker to narrow the visible rows; `Enter`/`Esc` closes; `F` clears. (#86)
- **Column sorting** (`src/input/orders.rs`, `src/input/positions.rs`) — `s` cycles the sort column; `S` toggles direction (Asc ↔ Desc) on both the Orders and Positions tables.

### Documentation
- **`docs/architecture.md`** — technology stack fully corrected (removed stale `apca`/`ratatui-textarea` entries, added all actual crates with versions); directory tree expanded with `src/input/`; Update/View function snippets corrected; data-flow diagram updated with `command_tx` channel.
- **`docs/ui-mockups.md`** — corrected Orders footer; added Position Detail modal section; fixed Symbol Detail trigger; added per-modal keyboard tables.
- **`docs/testing.md`** — test count updated 101 → 800; full `src/input/` + `src/ui/` test file layout.
- **`docs/future-features.md`** — Status column added; 7 issues marked ✅ Implemented.
- **`docs/library.md`** — new file: full library API reference with 6 usage examples.
- **`docs/account-management.md`** — new file: design spec for in-app credential entry, multi-profile support, and settings modal (Phases 1–3).

### Changed
- **About modal** — `A` opens an About modal with version, author, and project info baked in at compile time via `env!` macros.

[0.7.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.6.0...v0.7.0

## [0.6.0] — 2026-05-19

Adds live WebSocket chart streaming, order fill notifications, a P&L footer in the Positions panel,
clipboard copy, watchlist-removal confirmation, refresh spinner, status bar message queue, a Filled
Price column in Orders, and vim `gg`/`G` navigation. Internal refactoring consolidates repeated
formatting, navigation, and render-test helpers. Test count grows from **449 → 541**.

### Added

#### Charts
- **Live WebSocket chart streaming** (`src/handlers/stream.rs`, `src/ui/account.rs`) — intraday
  equity and position charts are fed with real-time quote ticks between REST poll cycles, giving
  smooth braille curve updates without waiting for the next 60-second poll.

#### Orders
- **Filled Price column** (`src/types.rs`, `src/ui/orders.rs`) — `filled_avg_price` field added to
  the `Order` type and surfaced as a new column in the Orders table so executed prices are always
  visible.
- **Order fill notifications** (`src/handlers/rest.rs`, `src/update.rs`) — when a polled order
  transitions to `filled`, a transient status bar message flashes "✓ \<SYMBOL\> order filled at
  $\<price\>" so traders are notified without leaving the current panel.

#### Positions
- **P&L summary footer row** (`src/ui/positions.rs`) — a pinned footer row below the Positions
  table shows aggregate unrealised P&L across all open positions in both dollar and percentage form.

#### Watchlist
- **Removal confirmation modal** (`src/update.rs`, `src/ui/`) — pressing `d` on a watchlist entry
  now shows a "Remove \<SYMBOL\> from watchlist?" yes/no confirmation before sending the delete
  command.

#### Keyboard
- **Clipboard copy** (`c` key, Positions/Watchlist/Orders) — copies the selected row's symbol to
  the system clipboard; confirmation shown in the status bar.
- **`gg` / `G` jump navigation** (Positions, Orders, Watchlist) — vim-style `gg` jumps to the
  first row; `G` jumps to the last row; `j`/`k` scroll one row at a time.

#### UX
- **Refresh spinner and last-updated timestamp** — header area shows a spinning Braille frame while
  a REST poll is in flight and the hh:mm:ss timestamp of the last successful refresh.
- **Status bar message queue** — rapid events (fill notifications, clipboard confirmations, errors)
  are queued and shown sequentially instead of overwriting each other.

### Refactored

- **`src/ui/formatting.rs`** (new) — shared `format_dollar`, `format_price`, `format_pct_ratio`,
  and `header_cell` helpers; removes duplicate private formatting functions from `positions.rs`,
  `account.rs`, and `orders.rs`.
- **`src/ui/test_helpers.rs`** (new) — `render_to_string(width, height, fn)` helper eliminates
  `TestBackend` boilerplate from every UI module's test section.
- **`ThemeColors::bordered_block`** (`src/ui/theme.rs`) — single call replaces all inline
  `Block::default().title().borders(ALL).border_style()` chains across the codebase.
- **`handle_nav_key` + `SelectionState` trait** (`src/input/mod.rs`) — extracted shared vim-nav
  logic works generically over both `ListState` and `TableState`; removes ~20 duplicated lines from
  each of the three input handlers.
- **`OrderEntryState::with_side` builder** (`src/app.rs`) — replaces manual field mutation in the
  modal handler.

### Tests

**541 tests total** (up from 449 in v0.5.0):

| Scope | Count |
|---|---|
| Library (`src/stream/`, `src/types.rs`, `src/config.rs`) | 99 |
| Binary crate (`src/app.rs`, `src/update.rs`, `src/handlers/`, `src/ui/`) | 413 |
| HTTP integration (`tests/client_tests.rs`) | 29 |

Coverage additions include:
- Live chart streaming event handlers
- Order fill notification detection and dispatch
- P&L footer rendering (zero positions, single, multi)
- Watchlist removal confirmation modal flow
- Clipboard copy keybinding paths
- `gg`/`G` navigation in all three table panels
- Status bar message queue ordering and dequeue behaviour
- Shared formatting helpers (`format_dollar`, `format_price`, `format_pct_ratio`, `header_cell`)

---

## [0.5.0] — 2026-05-18

Adds a `--dry-run` mode, persistent user preferences, runtime colour-theme switching, Windows
platform support, and braille line charts throughout the UI. Fixes paper-trading watchlist
display, market-closed price data, and a silent resize event that left the UI clipped after
terminal resize. Test count grows from **327 → 449**.

### Added

#### CLI
- **`--dry-run` flag** — intercepts order submissions and shows them as `[DRY-RUN]` in the status
  bar without transmitting to Alpaca. All read-only operations (account, positions, watchlist) still
  hit the configured environment.

#### User Preferences
- **Persistent TOML config** (`src/prefs.rs`) — preferences are saved to the OS config directory
  (`~/.config/alpaca-trader/prefs.toml` on Linux/macOS, `%APPDATA%\alpaca-trader\prefs.toml` on
  Windows). Supported prefs: `app.default_env` (paper/live), `ui.theme`.

#### UI
- **Runtime colour-theme switching** (`T` key) — cycles between the available colour themes
  without restarting; theme selection is persisted to `prefs.toml` automatically.
- **Braille line charts** — equity and intraday price charts upgraded from `Sparkline` to ratatui
  `Chart` with double-resolution braille canvas, giving a much sharper visual.

#### Platform
- **Windows support** — full CI matrix (`Test`, `Coverage`) now includes `windows-latest`;
  platform-conditional code paths for log directory resolution, syslog (unix-only), and keychain.

#### CI / Quality
- **Windows code coverage** — `cargo-llvm-cov` runs on both `ubuntu-latest` and `windows-latest`;
  both reports are merged in Codecov with `carryforward: true` flags (`Linux` / `Windows`).
- **`codecov.yml`** — project and patch thresholds (5%), flag groups defined, `src/main.rs` ignored.

### Fixed

- **Terminal resize ignored** (`src/update.rs`) — `Event::Resize` now sets `app.needs_redraw =
  true`; the main loop draws an extra frame immediately so the layout adapts without waiting for the
  next tick (up to 250 ms).
- **Watchlist paper-trading message** (`src/update.rs`) — a persistent "Watchlists unavailable in
  paper mode" notice is now shown when the paper endpoint signals the watchlist API is unsupported.
- **Watchlist price/Change% when market is closed** — REST snapshot data is now used to populate
  Price and Change% columns even when the market is closed and live quotes are unavailable.
- **`MessageVisitor` unused-struct warning on Windows** — `MessageVisitor` and all syslog-related
  helpers are now gated to `#[cfg(unix)]`, eliminating the dead-code warning that failed
  clippy `-D warnings` on Windows CI.

### Tests

**449 tests total** (up from 327 in v0.4.0):

| Scope | Count |
|---|---|
| Library (`src/stream/`, `src/types.rs`, `src/config.rs`) | 99 |
| Binary crate (`src/app.rs`, `src/update.rs`, `src/handlers/`, `src/ui/`) | 320 |
| HTTP integration (`tests/client_tests.rs`) | 29 |
| Doc-tests | 1 |

Coverage additions include:
- `resize_event_sets_needs_redraw` and `resize_event_does_not_quit_or_change_state`
- Logging module expanded to ~90% coverage (MessageVisitor, SyslogLayer, log-dir resolution)
- Orders and Positions UI renderer unit tests
- Client module improved coverage

---

## [0.4.0] — 2026-05-12

Adds the About modal, SELL SHORT from positions, up/down arrow navigation in Order Entry dropdowns,
OHLCV and intraday sparkline in Symbol Detail, Day/Open P&L fields in the Account panel, Volume
and Change% columns in the Watchlist, and PRE-MARKET / AFTER-HOURS state detection in the header.
Fixes the intraday sparkline stuck on "Loading…". Test count grows from **198 → 327**.

### Added

#### Modals
- **About modal** (`A` key — global): displays app name, version (from `CARGO_PKG_VERSION`),
  author info, project URLs, and license (`CARGO_PKG_LICENSE`); any key press closes it.
  `A → About this app` added to the Help overlay GLOBAL section and `A:About` to all status bars.
- **Symbol Detail modal** — OHLCV fields (Open, High, Low, Volume), intraday 1-minute price
  sparkline, and `w` key to toggle watchlist membership for the displayed symbol.

#### Panels
- **Account panel** — Day P&L and Open P&L fields with colour coding (green = positive,
  red = negative); Account number displayed alongside account status.
- **Watchlist panel** — Volume and Change% columns replace the previous Ask/Bid columns.
- **Header** — Market clock now correctly identifies and displays PRE-MARKET and AFTER-HOURS
  states in addition to OPEN and CLOSED.

#### Keyboard
- **`s` key** (Positions panel) — opens Order Entry pre-filled with the selected symbol and
  SELL SHORT side.
- **↑ / ↓ arrow keys** (Order Entry modal) — cycle through values in the Side, OrderType, and
  TimeInForce dropdown fields, mirroring the existing `←` / `→` behaviour.

### Fixed

- **Intraday sparkline stuck on "Loading…"** (`src/update.rs`) — `Event::IntradayBarsReceived`
  now correctly stores bars keyed by symbol and the Symbol Detail modal renders them immediately.

### Tests

**327 tests total** (up from 198 in v0.3.0):

| Scope | Count |
|---|---|
| Library (`src/stream/`, `src/types.rs`, `src/config.rs`) | 55 |
| Binary crate (`src/app.rs`, `src/update.rs`, `src/handlers/`, `src/ui/`) | 249 |
| HTTP integration (`tests/client_tests.rs`) | 23 |

Coverage additions include:
- Orders / Positions / Watchlist panel navigation (`j`/`k`/`g`/`G` and arrow keys)
- Mouse modal handler (`handle_modal_mouse`) — submit button, Side/OrderType radio clicks, Confirm yes/no
- Symbol Detail and About modal render paths
- Search handler `Backspace` and character-append edge cases
- Dashboard `render_status()` helper for all four tab contexts

---

## [0.3.0] — 2026-05-10

Introduces OS-native keychain credential storage with an interactive first-run provisioning flow, and replaces the `ALPACA_ENV` environment variable with a `--paper` CLI flag.

### Added

#### Credential Storage (`src/credentials.rs`)
- Tiered credential resolution: environment variables → OS-native keychain → interactive TTY prompt
- `credentials::resolve(AlpacaEnv)` must be called before `enable_raw_mode()` — it may print to stderr and read from stdin
- OS-native backends via platform-conditional `keyring` v3 — no C-library dependency on any platform:
  - macOS: Keychain Access (`apple-native`)
  - Windows: Credential Store (`windows-native`)
  - Linux: kernel keyutils (`linux-native`) — cross-compiles cleanly; no `libdbus`
- First-run interactive prompt via `rpassword` v7 — opens `/dev/tty` directly, unaffected by stdin redirection
- Prompts user to store credentials in the OS keychain after successful entry (default: yes)
- Graceful degradation when keychain is unavailable (locked, WSL, headless) — warns and continues session-only
- Clear error with instructions when running headless (no TTY) with no credentials configured

#### Library (`alpaca_trader_rs`)
- `ResolvedCredentials` — public struct carrying resolved `endpoint`, `key`, `secret`, and `env`
- `AlpacaConfig::from_credentials(ResolvedCredentials)` — new constructor; applies the same URL normalisation as `from_env`

### Changed

- **`--paper` CLI flag** replaces `ALPACA_ENV` env var for environment selection
  - `alpaca-trader` (no flag) → **live** account (real money, new default)
  - `alpaca-trader --paper` → paper account (simulated funds)
- **Credential resolution order** (highest → lowest priority):
  1. `ALPACA_API_KEY` + `ALPACA_API_SECRET` — unified pair; ideal for CI, Docker, systemd
  2. `LIVE_ALPACA_KEY` + `LIVE_ALPACA_SECRET` (or `PAPER_*`) — per-environment; developer `.env` files
  3. OS-native keychain — returning desktop users
  4. Interactive TTY prompt — first-run desktop
- **`AlpacaConfig::from_env(AlpacaEnv)`** — signature now takes the environment explicitly; `ALPACA_ENV` is no longer read
- `src/main.rs` — calls `credentials::resolve(env)` before `enable_raw_mode()`, then `AlpacaConfig::from_credentials()`
- `run.sh` — passes `--paper` to the binary instead of exporting `ALPACA_ENV`; `--live` kept as a no-op alias; `.env` loading is now optional
- `.env.example` — removed `ALPACA_ENV=paper`; clarified which vars belong to each environment
- `docs/credentials-setup.md`, `docs/architecture.md`, `docs/testing.md`, `README.md`, `docs/README.md` — all updated to document the new `--paper` flag and credential resolution flow

### ⚠️ Breaking Changes

- **Default environment changed from paper → live.** Users who relied on the old paper default must now pass `--paper` explicitly.
- `ALPACA_ENV` is no longer read. Setting it in the environment or `.env` file has no effect.
- `AlpacaConfig::from_env()` now requires an `AlpacaEnv` argument.

### Dependencies

- Added `rpassword = "7"` (TTY password prompts)
- Added `keyring = "3"` with platform-conditional native features (macOS / Windows / Linux)

---

## [0.2.0] — 2026-05-10

Completes the Phase 2 roadmap: live WebSocket streaming, wired async command channel, structured logging, mouse interaction, and a suite of reliability fixes. Test count grows from 101 → **188**.

### Added

#### Streaming (Phase 2)
- `src/stream/market.rs` — IEX WebSocket market data stream; subscribes to NBBO quotes for all watchlist symbols; live resubscription (with explicit `unsubscribe` for removed symbols) when the watchlist changes; exponential backoff reconnection (1 s → 30 s)
- `src/stream/account.rs` — Account/trade update WebSocket stream forwarding `TradeUpdate` events for order fills; same backoff reconnection strategy
- WebSocket connection status badges (`[MKT ●]` / `[ACCT ●]`) in the TUI header via `Event::StreamConnected` / `Event::StreamDisconnected`

#### Command Channel (Phase 2)
- `src/commands.rs` — `Command` enum (`SubmitOrder`, `CancelOrder`, `AddToWatchlist`, `RemoveFromWatchlist`) bridging the sync `update()` to async tasks
- `src/handlers/commands.rs` — async handler task that dispatches commands to `AlpacaClient`; live order submission and watchlist mutation now make real REST calls

#### Logging
- `src/logging.rs` — structured logging via `tracing` + `tracing-appender` + `syslog`; platform-appropriate log path (`$HOME/Library/Logs/` on macOS, `$HOME/.local/share/` on Linux); `RUST_LOG` env filter support

#### UX
- Mouse click handling — tab bar and Orders sub-tab labels are clickable; hit-testing uses actual rendered label widths
- Order Entry validation — rejects empty symbol, zero qty, or missing price on limit orders before dispatching
- Time-in-Force toggle (DAY / GTC) in Order Entry modal; market-closed warning blocks DAY orders when market is closed
- Status message auto-dismiss — status bar messages clear after 3 seconds
- Portfolio history sparkline — Account panel equity sparkline pre-populated from `GET /account/portfolio/history` at startup

#### Developer Experience
- `#![deny(missing_docs)]` enforced; `///` doc comments on every public library item; `//!` module docs on every public module
- CI `coverage` job — `cargo-llvm-cov --lcov` + Codecov upload; Codecov badge in README
- CI `release` workflow — pre-compiled binaries for `x86_64-linux`, `x86_64-darwin`, `aarch64-darwin` on `v*` tag pushes; Release badge in README
- `[profile.release]` — `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"` (~30–50% binary size reduction)
- `RUSTDOCFLAGS: "--cfg docsrs -D warnings"` in CI docs job

### Fixed

- **Stream unsubscribe on symbol removal** (`src/stream/market.rs`) — Alpaca IEX merges subscriptions; explicit `unsubscribe` frame now sent before re-subscribe when symbols are removed
- **Client header panic** (`src/client.rs`) — non-ASCII / space-containing API keys now return `Err` instead of panicking in `AlpacaClient::new`
- **Logging init without `$HOME`** (`src/logging.rs`) — graceful fallback to temp directory when `$HOME` is unset
- **Tab bar hit-test** — mouse clicks on tab labels use rendered text widths, not fixed offsets
- **Orders sub-tab hit-test** (`src/handlers/input.rs`) — sub-tab click areas use exact rects from the last `render()` pass
- **Closed command channel** (`src/handlers/commands.rs`) — full or closed channel handled gracefully instead of silently dropped

### Changed

- `update.rs` refactored into per-panel input submodules under `src/handlers/`
- `App` now holds `command_tx` (`mpsc::Sender<Command>`) and `symbol_tx` (`watch::Sender<Vec<String>>`) channels
- `update()` `WatchlistUpdated` handler pushes updated symbol list to the market stream for live resubscription
- README Status table: all four Phase 2 items marked **Done**; test count updated to 188
- `Cargo.toml` version bumped to `0.2.0`

### Tests

188 total (43 lib + 126 binary + 19 HTTP integration):

- 8 WebSocket integration tests (auth success, auth failure, cancellation, reconnect-after-close) × 2 stream modules
- 2 unsubscribe integration tests (removal triggers unsubscribe frame; addition does not)
- Regression tests for non-ASCII API key header construction

---

## [0.1.0] — 2026-05-10

First release. Ships as both an integratable Rust library and a standalone TUI trading dashboard.

### Added

#### Library (`alpaca_trader_rs`)
- `AlpacaConfig` — resolves paper/live credentials from `.env` at startup via `ALPACA_ENV` + `LIVE_`/`PAPER_` prefixed variables
- `AlpacaClient` — async REST client wrapping all core Alpaca v2 endpoints:
  - `get_account`, `get_positions`, `get_orders`, `submit_order`, `cancel_order`
  - `get_clock`, `list_watchlists`, `get_watchlist`, `add_to_watchlist`, `remove_from_watchlist`
- Domain types with full `serde::Deserialize` support: `AccountInfo`, `Position`, `Order`, `OrderRequest`, `OrderSide`, `OrderType`, `TimeInForce`, `Quote`, `MarketClock`, `Watchlist`, `WatchlistSummary`, `Asset`
- `Event` enum shared between the library streams and the TUI app

#### TUI App (`alpaca-trader` binary)
- Elm Architecture (TEA) event loop: typed `Event` channel, `update(app, event)` dispatch, `render(frame, app)` pure view
- **Account panel** — equity, buying power, cash, long market value, PDT flag, intraday equity sparkline
- **Watchlist panel** — live asset table with ask/bid prices from REST, inline `/` search filter, `a`/`d` add/remove
- **Positions panel** — unrealised P&L per position with totals footer, live price column
- **Orders panel** — Open / Filled / Cancelled sub-tabs switchable with `1`/`2`/`3` (context-sensitive: these keys switch global panels from other tabs)
- **Order Entry modal** — Symbol, Side (BUY/SELL), Type (LIMIT/MARKET), Qty, Price fields; live Est. Total; buying power indicator; `Tab` field navigation
- **Symbol Detail modal** — ask/bid, exchange, asset flags (tradable, shortable, fractionable, ETB)
- **Help overlay** — full keyboard reference (`?`)
- **Confirm modal** — for order cancel and watchlist removal actions
- **Add Symbol modal** — type-to-search ticker input
- Background tasks: REST polling every 5 s with immediate refresh on `r`; crossterm `EventStream` input task; 250 ms tick for clock updates
- Graceful shutdown via `tokio_util::sync::CancellationToken`; terminal raw mode restored on exit
- `run.sh` script with `--paper` / `--live` flags; `ALPACA_ENV` in `.env` selects the active environment

#### Tests (101 total)
- `types.rs` — serde round-trips, enum `as_str()`, `OrderRequest` serde rename (`order_type` → `"type"`)
- `config.rs` — paper/live env resolution, slash trimming, MSRV, missing-var error paths (using `temp-env`)
- `app.rs` — `Tab`/`OrderField` navigation cycles, `filtered_orders()`, `push_equity()` cap at 120 entries, watchlist search filtering
- `update.rs` — all `Event` variants → state mutations; all keyboard paths including modal field editing, search mode, context-sensitive `1`/`2`/`3`
- `handlers/rest.rs` — `poll_once` emits all five event types; error path sends `StatusMsg`; cancellation exits cleanly
- `tests/client_tests.rs` — all 11 `AlpacaClient` HTTP methods against a `wiremock` mock server, including auth headers and query params

#### CI / Tooling
- GitHub Actions: Format, Clippy (`-D warnings`), Test (ubuntu + macos), MSRV (1.88), Docs
- Security audit workflow (`cargo audit`) on Cargo file changes and weekly schedule
- Dependabot for `cargo` and `github-actions` dependency updates (weekly)
- `rust-version = "1.88"` declared in `Cargo.toml`

#### Documentation
- `docs/architecture.md` — TEA design, library/app boundary, module layout, data flow diagram
- `docs/credentials-setup.md` — paper and live API key setup, env var reference
- `docs/ui-mockups.md` — ASCII mockups for all panels and modals, full keyboard/mouse interaction spec
- `docs/api-research.md` — live-tested REST endpoint shapes and watchlist API notes
- `docs/testing.md` — testing strategy, mock patterns, bugs found during testing
- `docs/github-actions.md` — GitHub Actions reference for Rust projects
- `docs/licensing.md` — license types and Collaboration Agreement process

### Fixed

- `&id[..8]` panic in order cancel confirm when order ID is shorter than 8 bytes — now uses `id.len().min(8)`
- `1`/`2`/`3` keys in Orders panel were intercepted by the global tab-switch handler, making sub-tab switching unreachable — added `if app.active_tab != Tab::Orders` guards on the global arms
- `collapsible_match` clippy errors across all three panel key handlers and the Order Entry modal field handler — moved `if` conditions into match arm guards
- `dtolnay/rust-toolchain@1.100` typo in CI (Rust 1.100.0 does not exist) — corrected to `@1.88`
- `reqwest 0.13` breaking change: `.query()` moved behind the `query` feature — added `"query"` to reqwest features

### Dependencies

| Crate | Version | Role |
|---|---|---|
| `tokio` | 1 | Async runtime |
| `reqwest` | 0.13 | HTTP client (`json` + `query` features) |
| `tokio-tungstenite` | 0.29 | WebSocket (Phase 2) |
| `serde` / `serde_json` | 1 | Serialization |
| `dotenvy` | 0.15 | `.env` loading |
| `anyhow` | 1 | Error handling |
| `chrono` | 0.4 | Date/time |
| `ratatui` | 0.30 | TUI rendering |
| `crossterm` | 0.29 | Terminal backend |
| `wiremock` | 0.6 | HTTP mocking (dev) |
| `temp-env` | 0.3 | Env var scoping (dev) |

---

[0.6.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v0.1.0
