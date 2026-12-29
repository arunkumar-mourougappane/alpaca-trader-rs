# Release Notes — v1.3.1

**Release date:** 2026-12-29
**MSRV:** Rust 1.89+ (unchanged)
**Previous release:** [v1.3.0](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v1.3.0)

---

## Overview

v1.3.1 is a **packaging release with no code changes**. It is the first release without an Intel Mac binary. If you are on v1.3.0, there is nothing new to install.

---

## Removed

- **Intel Mac binary** (`alpaca-trader-x86_64-apple-darwin.tar.gz`). macOS 26 is the last release for Intel Macs.

Binaries are attached for Linux (`x86_64`), macOS on Apple Silicon, and Windows (`x86_64` and `aarch64`).

---

## Upgrade Notes

- **Intel Mac users:** stay on the v1.3.0 binary, which behaves the same, or build from source with `cargo install alpaca-trader-rs`.
- **Library users:** nothing to change.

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
