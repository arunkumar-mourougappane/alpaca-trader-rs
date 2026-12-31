# Release Notes — v1.6.0

**Release date:** 2026-12-31
**MSRV:** Rust 1.89+ (unchanged)
**Previous release:** [v1.5.0](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v1.5.0)

---

## Overview

v1.6.0 lets library users **list assets**, to search by name or check many symbols without one request per symbol. The terminal app behaves as it did in v1.5.0.

---

## Added

- **`AlpacaClient::list_assets(status, asset_class)`** returns every matching `types::Asset` (`GET /v2/assets`). A filter left as `None` is not sent.

---

## Upgrade Notes

- **Library users:** the change is additive.
- The response is not paginated and holds tens of thousands of records, so fetch it once and cache it.
- Without an asset class the list holds crypto as well as US equities, although Alpaca documents `us_equity` as the default.
- A filter value Alpaca does not recognise gives an empty list, not an error.
- Inactive assets can have an empty `name`.
- `Asset` has no `status` field, so a list read without a status filter does not say which assets are active.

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
