# Release Notes — v1.3.0

**Release date:** 2026-12-29
**MSRV:** Rust 1.89+ (was 1.88)
**Previous release:** [v1.2.0](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v1.2.0)

---

## Overview

v1.3.0 is about **getting the time right**. Market sessions follow US Eastern wall-clock times and the exchange calendar, and the app shows Eastern time throughout. The footer no longer gets stuck or loses errors, and the library can fetch orders by symbol.

**App users** should take it: the session label was wrong for part of every pre-market and on early-close days and holidays. **Library users** should read *Library Changes* first: the minimum Rust version rose and `market_state` gives different answers.

---

## Fixes

- **Wrong market session.** 4:00 to 5:30 AM ET showed as after-hours, and early-close days and holidays were wrong.
- **Extended-hours orders were refused overnight.**
- **The header showed your local time labelled "ET"** (#273). The Orders tab showed unlabelled UTC.
- **History and equity chart dates used your machine's time zone**, so an evening fill could be dated to another day, in the History tab and its CSV export.
- **"Loading…" never cleared** and held back every later message (#272).
- **An error could stay in the footer** and hide later messages (#272).
- **A failed clock poll was silent**, leaving a stale session label on screen.

---

## New Features

### Fetch orders by symbol — #285

Once a bracket order's entry has filled, its stop-loss leg is `held`, and `get_orders("open")` leaves it out. Ask by symbol instead of reading your whole history:

```rust
let symbols = ["AAPL".to_string()];
let orders = client.get_orders_for_symbols("all", &symbols).await?;
```

`"all"` also returns the take-profit leg and cancelled, filled and expired orders, and both legs exist before the entry fills. See the [library guide](docs/library.md) for how to filter.

### Extended-hours orders

GTC limit orders are now accepted for extended hours, and order entry allows them in the overnight session. Not every symbol trades overnight; Alpaca rejects those that do not.

---

## Library Changes

| Item | Change |
|---|---|
| Minimum Rust version | 1.89, was 1.88 |
| `AlpacaClient::get_orders_for_symbols` | new |
| `types::MarketClock::accepts_extended_hours` | new |
| `types::MarketClock::market_state` | Eastern wall-clock sessions and the scheduled NYSE calendar, was time left until the next open |
| Dependencies | `jiff` added, with its time zone database built in, also with `default-features = false` |

No public item was removed and no signature changed.

---

## Security

`serde_json` is updated to 1.0.157 for RUSTSEC-2026-0649, -0650 and -0659. Release binaries include it. Library users choose their own version: run `cargo update -p serde_json`.

Also updated in `Cargo.lock`: `serde` 1.0.230 (1.0.229 was yanked), `uuid` 1.30.0, `thiserror` 2.0.24, `chrono` 0.4.46 and `hyper-util` 0.1.22.

---

## Tests

**1981 tests total** (1959 in v1.2.0), all passing:

| Scope | Count |
|---|---|
| Library (`src/lib.rs`) | 458 |
| App (`src/main.rs`) | 1450 |
| HTTP integration (`tests/client_tests.rs`) | 44 |
| Payload round-trips (`tests/payload_roundtrip.rs`) | 25 |
| Proxy environment (`tests/proxy_env_tests.rs`) | 1 |
| Doc-tests | 3 |

Counts are from a local run on macOS; CI also runs Linux and Windows, and builds and tests the library with `--no-default-features`. The tests use fake servers; they do not call Alpaca.

---

## Upgrade Notes

- **App users:** `config.toml` is read as before. Dates and times are now Eastern, so History and exported trade dates can differ from those v1.2.0 gave.
- **Library users:** use Rust 1.89 or later and update to `alpaca-trader-rs = "1.3"`. If you relied on how `market_state` chose between pre-market, after-hours and closed, check it against the new boundaries.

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
