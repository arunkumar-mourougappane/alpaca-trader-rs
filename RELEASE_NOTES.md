# Release Notes — v0.9.0

**Release date:** 2026-11-29
**MSRV:** Rust 1.88+ (unchanged)
**Previous release:** [v0.8.2](https://github.com/arunkumar-mourougappane/alpaca-trader-rs/releases/tag/v0.8.2)

---

## Overview

v0.9.0 is a **feature release**. The headline changes:

1. **Runtime paper ↔ live account switch** — press `W`, confirm, and the app reconnects to the other account without a restart
2. **News headlines** in the symbol and position detail modals
3. **Watchlist bulk import and export** — paste a list of symbols to add them in one request, or copy the watchlist out
4. **Configurable logging** — `--log-file`, `--log-level` and `--log-format` (text or JSON), with matching config keys
5. **Shell completions** — `alpaca-trader completions <SHELL>` for bash, zsh, fish, PowerShell and elvish
6. **HTTP / SOCKS5 proxy support** for both REST requests and the WebSocket streams
7. **A market-status indicator** in the header with an open/close countdown

It also fixes the **account panel never populating against the LIVE API**, and ships a **security refresh** that clears 12 RustSec advisories in transitive dependencies.

**Take this release if** you use the LIVE API (the account fix), run behind a proxy, or want any of the features above. **Library users:** a few public items changed — see [Library API changes](#library-api-changes).

---

## New Features

### Switch between paper and live accounts (`W`) — #225

`W` opens a confirmation modal. On confirm, the REST, command and both WebSocket tasks are restarted for the other environment, all account data is reset, and the header badge flips between **[PAPER]** and **[LIVE]**. Your theme, price alerts and `--dry-run` setting carry over, and results still in flight from the old account are discarded so they can't appear under the new one.

The other account's credentials are loaded with the same lookup used at startup (env vars, then the OS keychain) but are **never prompted for** while the TUI owns the terminal. So both accounts' credentials need to be stored already; if they can't be loaded, the current session keeps running and the status bar says why.

### News in the detail modals — #226

The Symbol Detail and Position Detail modals list up to 10 recent headlines from Alpaca's news endpoint as `▸ headline  (source, age)`. `j`/`k` (or `↓`/`↑`) move the highlight and `Enter` copies the article link to the clipboard. Headlines are fetched when the modal opens and cached per symbol for the session; a failed fetch is not cached, so reopening the modal retries.

### Watchlist bulk import and export — #227

| Key | Action |
|---|---|
| `I` | Open the import dialog. Paste or type symbols separated by commas, spaces or newlines; a live line shows `N new · N duplicate · N invalid`. `Enter` adds every valid new symbol in a single `PUT /watchlists/{id}`. |
| `E` | Copy the watchlist to the clipboard as a comma-separated list (shown in the status bar if the clipboard is unavailable). |

**Bracketed paste is now enabled**, so a pasted newline separates symbols instead of submitting the dialog. Outside the import dialog a paste is replayed as key presses, as before. A terminal without bracketed-paste support will still submit on the first newline.

The import sends the existing symbols plus the new ones, so it replaces the watchlist as the app last saw it; a change made elsewhere in between would be overwritten.

### Logging options — #228

```bash
alpaca-trader --log-file ~/alpaca.log --log-level debug --log-format json
```

| Flag | Config key (`[app]`) | Notes |
|---|---|---|
| `--log-file PATH` | `log_file` | Written as `PATH.YYYY-MM-DD`, rotated daily, the last 5 files kept. `~` is expanded in the config. |
| `--log-level LEVEL` | `log_level` | `error`, `warn`, `info`, `debug`. Overrides `RUST_LOG`. |
| `--log-format FORMAT` | `log_format` | `text` (default) or `json` (one object per line). |

Command-line flags override the config file. With none of them set, logging behaves exactly as in v0.8.2 (daily file in the platform log directory, never pruned). There is no size-based rotation, because the underlying appender only rotates by time.

### Shell completions — #229

`alpaca-trader completions <SHELL>` prints a completion script to stdout. It completes flags, their values (`--log-level`, `--log-format`, `--reset paper|live`) and `--log-file` paths, and it works with no credentials or config. Installation commands for each shell are in the [docs/cli.md](docs/cli.md#shell-completions).

### Proxy support for REST and WebSockets — #214, #215

The HTTP / SOCKS5 proxy saved in Preferences (or `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY`) is now honoured. REST uses it directly; the WebSocket streams are tunnelled through HTTP CONNECT or SOCKS5 (`socks5h://` for proxy-side DNS), with optional authentication. Saved preferences win over environment variables, and `socks5` wins over `http` if both are set.

An invalid proxy URL **fails loudly** (a startup error for REST, a failed connect for the streams) instead of silently connecting directly, so a typo can't bypass a required proxy. `https://` proxies are rejected for WebSockets.

The proxy code has been tested against local proxies with real traffic; it has not been tried against a production proxy such as squid.

### Market status in the header — #213

The header shows a glyph and countdown such as `● OPEN  closes in 2h 14m` or `○ CLOSED  opens in 16h 30m`. The countdown is computed at render time, so it stays accurate between clock polls.

---

## Bug Fixes

- **Account panel empty against LIVE** (#211) — `GET /v2/account` no longer returns `daytrade_count` or `pattern_day_trader`. Both were required fields, so every poll failed with `missing field` and the panel never populated. They are now optional and show `N/A` when absent.
- **Lost HTTP status on `GET /account`** (#211) — a 401/403 was reported as "parse failed". It now reports the status code, and REST poll failures are written to the log file with the full error chain.
- **Proxy fields in Preferences** (#211) — letters, `:` and `/` were silently dropped, so a proxy URL could not be typed. The Proxy section is now free text; numeric fields keep their digit filter.
- **Tests touching the real keychain** (#216) — unit tests read, overwrote and deleted the credentials the app stores, and could hang on a macOS keychain prompt. They now use an in-memory store. Production behaviour is unchanged. If you ran `cargo test` on a machine with stored credentials before this, check they still exist.

---

## Security

`cargo audit` now reports **no vulnerabilities**. This release clears 12 advisories in transitive dependencies:

| Crate | Change | Advisories | PR |
|---|---|---|---|
| `quinn-proto` | 0.11.17 → 0.11.19 | RUSTSEC-2026-0338, -0340, -0343 (remotely triggerable panics) | #207 |
| `rustls` | 0.23.45 → 0.23.46 | RUSTSEC-2026-0346, -0347, -0348, -0349 (secrets exposed via `Debug`, data sent after ECH rejection, unbounded Brotli certificate decompression, key-exchange downgrade) | #207 |
| `rustls-webpki` | 0.103.15 → 0.103.16 | RUSTSEC-2026-0382 (accepts distrusted intermediates) | #207 |
| `webpki-root-certs` | 1.0.9 → 1.0.11 | RUSTSEC-2026-0383 (bundled roots trust distrusted intermediates) | #207 |
| `quinn-udp` | 0.5.15 → 0.5.16 | RUSTSEC-2026-0538 (receive loop can spin after a truncated datagram) | #219 |
| `rustix` | 1.1.4 → 1.1.6 | RUSTSEC-2026-0486 (unsound xattr functions) | #219 |
| `url` | 2.5.8 → 2.5.9 | RUSTSEC-2026-0592 (stack overflow in `Url::origin()` on nested `blob:` URLs) | #219 |

A yanked `clipboard-win` (5.4.1 → 5.4.3, a Windows-only dependency of `arboard`) was also replaced (#207). All are lockfile changes. The one remaining `cargo audit` item is the allowed warning that `chrono` is unmaintained (RUSTSEC-2026-0543).

If you depend on `alpaca-trader-rs` as a library, your own lockfile decides these versions; run `cargo update` to pick them up.

---

## Dependency Updates

Direct dependencies:

| Crate | v0.8.2 | v0.9.0 | PR |
|---|---|---|---|
| `anyhow` | 1.0.104 | 1.0.105 | #223 |
| `arboard` | 3.6.1 | 3.7.0 | #207 |
| `clap` | 4.6.7 | 4.6.10 | #221, #222 |
| `clap_complete` | — | 4.6.12 | #229 |
| `hyper-util` | 0.1.20 | 0.1.21 | #217 |
| `rpassword` | 7.5.4 | 7.5.5 | #219 |
| `serde_json` | 1.0.151 | 1.0.154 | #209 |
| `tokio` | 1.53.1 | 1.54.1 | #207, #210 |
| `tokio-test` | 0.4.5 | 0.4.6 | #203 |
| `tokio-util` | 0.7.19 | 0.7.20 | #205 |
| `toml` | 1.1.6+spec-1.1.0 | 1.2.1+spec-1.1.0 | #204, #220 |

Feature changes in `Cargo.toml`: `reqwest` gains `socks` (without it a SOCKS5 proxy builds but every request fails), `tracing-subscriber` gains `json`, and `hyper-util` is a direct dependency with only the `client-proxy` feature. The locked package count goes from 450 to 452. The redundant `package.homepage` is removed (it duplicated `package.repository`).

---

## Library API Changes

These public items changed and can break code that depends on the `alpaca-trader-rs` crate:

| Item | Change |
|---|---|
| `types::AccountInfo::daytrade_count` | `u32` → `Option<u32>` |
| `types::AccountInfo::pattern_day_trader` | `bool` → `Option<bool>` |
| `logging::init` | `init()` → `init(&LogSettings)`; pass `&LogSettings::default()` for the old behaviour |
| `events::Event` | new variants `Paste`, `NewsReceived`, `NewsFailed` — exhaustive `match`es need new arms |
| `commands::Command` | new variants `FetchNews`, `ImportWatchlist` — same |
| `prefs::AppSection` | new fields `log_file`, `log_level`, `log_format` — struct-literal construction needs them or `..Default::default()` |

Additions: `AlpacaClient::with_proxy`, `AlpacaClient::get_news`, `AlpacaEnv::label`, `AppPrefs::load_quiet`, `types::{NewsArticle, NewsResponse}`, `logging::{LogSettings, LogLevel, LogFormat}`, and the new `proxy` and `completions` modules.

---

## Tests

**1435 tests total** (1254 in v0.8.2), all passing:

| Scope | Count |
|---|---|
| Library (`src/lib.rs`: `types`, `config`, `stream`, `prefs`, `logging`, `proxy`, `completions`) | 214 |
| App (`src/main.rs`: `app`, `update`, `input/*`, `ui/*`, `handlers/*`) | 1187 |
| HTTP integration (`tests/client_tests.rs`) | 33 |
| Doc-tests | 1 |

Counts are from a local run on macOS; CI also runs Linux and Windows.

---

## Upgrade Notes

- **A saved proxy is now used.** Previously the proxy in Preferences had no effect on REST requests or WebSockets. If you have one saved that you did not intend to use, clear it before upgrading.
- **New keys:** `W` (switch account, global), and `I` / `E` (import / export, Watchlist tab). None replaces an existing binding.
- **Bracketed paste is enabled** while the app runs. Pasting still works everywhere; only the import dialog treats newlines specially.
- **`config.toml`** is read unchanged. The three new `[app]` keys (`log_file`, `log_level`, `log_format`) are optional and appear as commented examples in newly written configs; if you set them, they are preserved when the app saves preferences.
- **Switching accounts needs both accounts' credentials stored** (env vars or keychain). Run once with `--paper` and once without to store each.
- On **LIVE accounts**, day-trade count and PDT status show `N/A` instead of a number when Alpaca omits them.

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
