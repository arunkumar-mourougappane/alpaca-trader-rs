# Release Notes — v1.2.0

**Release date:** 2026-12-05
**MSRV:** Rust 1.88+ (unchanged)
**Previous release:** [v1.1.0](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v1.1.0)

---

## Overview

v1.2.0 is a **reliability release**. The account stream now delivers trade updates on paper, REST requests and stream connections can no longer hang, and order listing returns everything. The library also gains order lookup by your own ID and adjusted historical bars.

**App users** should take it, especially on paper. **Library users** should read *Library API Changes* first: some errors are classified differently and two structs gained a field.

---

## Fixes

- **Paper trade updates were dropped** (#256). The paper endpoint sends them as binary frames, which were ignored: the stream showed as connected and no fill or cancel arrived.
- **A rejected login looked like success** (#257). Bad credentials left the account stream "connected" and silent.
- **Streams could stall** (#264, #266). Each attempt now has 30 seconds to connect and log in.
- **The reconnect limit counted a whole session** (#264, #266). A good connection now resets it, so it limits consecutive failures; a server that accepts the login and drops at once is retried indefinitely.
- **REST requests could hang** (#258). There was no timeout.
- **A refused order read as "authentication failed"** (#260). Insufficient buying power is no longer reported as a bad key.
- **Orders went missing past 100** (#261). An old resting stop could drop out of the Orders panel.

---

## New Features

### Find an order after a failed submission — #259

Set `OrderRequest::client_order_id`, and if the submission times out or the connection drops, ask what happened before sending it again:

```rust
let found = client.get_order_by_client_order_id("rebalance-42").await;
```

### Adjusted historical bars — #262

```rust
let bars = client
    .get_historical_bars_adjusted("AAPL", "1Day", start, end, &[Adjustment::Split])
    .await?;
```

`get_historical_bars` is unchanged and still returns raw prices.

### Configurable timeouts — #258

`AlpacaClient::with_timeouts` changes the defaults of 10 seconds to connect and 30 seconds per request.

---

## Library API Changes

| Item | Change |
|---|---|
| `types::Order`, `types::OrderRequest` | new public field `client_order_id: Option<String>` |
| `types::Adjustment` | new enum |
| `client::Timeouts` | new struct |
| `AlpacaClient` | new `with_timeouts`, `get_order_by_client_order_id`, `get_historical_bars_adjusted` |
| `error::Error` | new variants `Timeout` and `Incomplete` |
| HTTP 403 | now `Error::Api`, was `Error::Auth` |
| Expired time limit | now `Error::Timeout`, was `Error::Network` |
| `get_orders` | returns every matching order, was at most 100 |
| Retries | a timed-out `GET` is retried |

**Source break:** a struct literal that lists every field of `Order` or `OrderRequest` must now set `client_order_id`. `OrderRequest` literals ending in `..Default::default()` are unaffected. This ships in a minor release, so a `"1.1"` requirement will pick it up on `cargo update`.

---

## Tests

**1959 tests total** (1919 in v1.1.0), all passing:

| Scope | Count |
|---|---|
| Library (`src/lib.rs`) | 447 |
| App (`src/main.rs`) | 1439 |
| HTTP integration (`tests/client_tests.rs`) | 44 |
| Payload round-trips (`tests/payload_roundtrip.rs`) | 25 |
| Proxy environment (`tests/proxy_env_tests.rs`) | 1 |
| Doc-tests | 3 |

Counts are from a local run on macOS; CI also runs Linux and Windows, and builds and tests the library with `--no-default-features`. The tests use fake servers; they do not call Alpaca.

---

## Upgrade Notes

- **App users:** `config.toml` is read as before. The Orders panel now shows every open order and the 100 newest closed ones. With bad credentials the account stream now shows as reconnecting instead of connected.
- **Library users:** update to `alpaca-trader-rs = "1.2"`, then:
  - add `client_order_id: None` to any `Order` or `OrderRequest` literal that lists every field;
  - if you matched `Error::Auth` for 403, match `Error::Api { status: 403, .. }`;
  - if you matched `Error::Network` for timeouts, match `Error::Timeout`;
  - if you relied on `get_orders` being one short request, use `get_closed_orders` for closed history.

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
