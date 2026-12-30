# Release Notes — v1.4.0

**Release date:** 2026-12-29
**MSRV:** Rust 1.89+ (unchanged)
**Previous release:** [v1.3.1](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v1.3.1)

---

## Overview

v1.4.0 lets library users **bound an order lookup by submit time**, so it need not read a symbol's whole order history. The terminal app behaves as it did in v1.3.1.

---

## Added

- **`AlpacaClient::get_orders_for_symbols_after(status, symbols, after)`** reads only orders submitted after an RFC 3339 time, such as `2026-03-01T00:00:00Z`.

---

## Upgrade Notes

- **Library users:** the change is additive. `get_orders_for_symbols` is unchanged.
- **Do not take `after` from a bracket's entry.** The stop-loss leg is submitted slightly before the entry and keeps that time, so a bound at the entry's `submitted_at` leaves the stop-loss out. Use a time before the bracket was placed.
- The bound is on submission time, not on when an order filled or last changed. Passing back an order's own `submitted_at` can return that order again.
- Alpaca ignores a blank `after`, which reads the whole history.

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
