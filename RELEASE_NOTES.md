# Release Notes — v1.1.0

**Release date:** 2026-12-05
**MSRV:** Rust 1.88+ (unchanged)
**Previous release:** [v1.0.0](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v1.0.0)

---

## Overview

v1.1.0 is a **small library release**. It adds one field, `Order::stop_price`, so the price of a resting stop order can be read back. The terminal app is unchanged.

**Take this release if** you use `alpaca-trader-rs` as a library and manage `stop` or `stop_limit` orders. **If you build `Order` values by struct literal, read *Library API Changes* first.**

---

## New Features

### Read a resting stop order's price — #253, #254

Alpaca has always sent `stop_price` on an order, and `OrderRequest` could place a stop with one, but `Order` dropped it on the way in. A program could see that a stop existed (`order_type` contains `"stop"`) but not where it was. It can now:

```rust
for o in client.get_orders("open").await? {
    if let Some(stop) = o.stop_price {
        println!("{} stop at ${stop}", o.symbol);
    }
}
```

`stop_price` is an `Option<Decimal>`. It is `None` for market and limit orders, and for a `null`, an empty string or a missing key. It keeps the scale Alpaca sent, so `"96.00"` is `96.00`, and a value that is not a number is an `error::Error::Decode` rather than a silent `None`. A `stop_limit` order has both `stop_price` and `limit_price`.

---

## Library API Changes

| Item | Change |
|---|---|
| `types::Order` | new public field `stop_price: Option<Decimal>` |

Reading orders, deserialising them and every existing field are unaffected. **Code that constructs an `Order` with a struct literal must set the new field** (`stop_price: None`), because `Order` is not `#[non_exhaustive]`. `Order` is a response type that callers mostly receive, which is why this ships as a minor release; making the response types `#[non_exhaustive]` so a new field is never a break would itself be a breaking change and is left for a major release.

`Order` still ignores `order_class` and `legs`, so a bracket order's legs arrive only inside the parent.

---

## Tests

**1919 tests total** (1910 in v1.0.0), all passing:

| Scope | Count |
|---|---|
| Library (`src/lib.rs`) | 421 |
| App (`src/main.rs`) | 1437 |
| HTTP integration (`tests/client_tests.rs`) | 33 |
| Payload round-trips (`tests/payload_roundtrip.rs`) | 24 |
| Proxy environment (`tests/proxy_env_tests.rs`) | 1 |
| Doc-tests | 3 |

A new fixture, `order_stop_new.json`, checks that a stop's price round-trips as the same string. Counts are from a local run on macOS; CI also runs Linux and Windows, and builds and tests the library with `--no-default-features`.

---

## Upgrade Notes

- **App users:** nothing changes. `config.toml` is read as before.
- **Library users:** add `stop_price: None` wherever you build an `Order` with a struct literal. Update the dependency to `alpaca-trader-rs = "1.1"`.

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
