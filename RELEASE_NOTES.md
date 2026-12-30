# Release Notes — v1.5.0

**Release date:** 2026-12-29
**MSRV:** Rust 1.89+ (unchanged)
**Previous release:** [v1.4.0](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v1.4.0)

---

## Overview

v1.5.0 adds the **market calendar** to the library: which days the market trades, and when each one opens and closes. The terminal app behaves as it did in v1.4.0.

---

## Added

- **`AlpacaClient::get_calendar(start, end)`** returns one `types::CalendarDay` for each trading day from `start` to `end` (`YYYY-MM-DD`). Half days show their early close.

---

## Upgrade Notes

- **Library users:** the change is additive.
- Weekends and holidays are absent from the result. Dates outside the calendar Alpaca publishes also give an empty list, which does not show that the market is shut then.
- Alpaca ignores a blank `start` or `end`, which leaves that side of the range unbounded.
- Times are New York local time without an offset. `open` and `close` are written `HH:MM`, `session_open` and `session_close` `HHMM`.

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
