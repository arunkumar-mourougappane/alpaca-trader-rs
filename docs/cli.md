# Command-line options

```text
alpaca-trader [OPTIONS] [COMMAND]
```

Run `alpaca-trader --help` for the authoritative list.

| Option | What it does |
|---|---|
| *(none)* | Connect to the **live** account (real money), unless `default_env = "paper"` is set in the config file. |
| `--paper` | Connect to the paper-trading account (simulated funds). |
| `--dry-run` | Simulate order submissions: read-only calls (account, positions, watchlist, …) still use the selected environment, but orders are never sent. |
| `--reset paper\|live` | Delete the stored keychain credentials for that environment and exit. |
| `--log-file PATH` | Write logs to `PATH` instead of the default location. See [Logging](#logging). |
| `--log-level LEVEL` | `error`, `warn`, `info` or `debug`. |
| `--log-format FORMAT` | `text` (default) or `json`. |
| `completions SHELL` | Print a shell completion script. See [Shell completions](#shell-completions). |

## Config file

Preferences live in `config.toml` (created on first run, editable in the app with `P`):

| OS | Location |
|---|---|
| macOS | `~/Library/Application Support/alpaca-trader/config.toml` |
| Linux | `~/.config/alpaca-trader/config.toml` |
| Windows | `%APPDATA%\alpaca-trader\config.toml` |

Command-line options override the config file.

## CSV snapshots

Press `X` on the Positions tab to write the current positions to a timestamped CSV file, for spreadsheets or scripts. The status bar shows where it went. Nothing is written if there are no positions.

Files are named `YYYY-MM-DD_HH-MM-SS.csv` and have these columns, with amounts exactly as Alpaca returns them (a position's `"150.00"` is written as `150.00`, not `150`):

```text
timestamp,symbol,qty,market_value,avg_cost,unrealized_pl,unrealized_plpc,current_price
```

### Trade history

Press `X` on the History tab (`5`) to write the trades on screen to `trades_YYYY-MM-DD_HH-MM-SS.csv` in the same directory. Only the rows that pass the symbol and date filters are written, and nothing is written if there are none.

```text
date,symbol,side,qty,avg_fill,realized_pl
```

`realized_pl` is rounded to cents and left empty for trades that only opened or added to a position. Quantities and prices are parsed from Alpaca's decimal strings, so they are not byte-for-byte what the API returned.

#### How realised P&L is derived

Alpaca reports no P&L per order. The History tab matches fills against each other per symbol, first in, first out: a sell closes the oldest open long lots, a buy covers the oldest open short lots. A trade that closes part of a position shows the P&L of that part. Limits, all inherent to working from orders alone:

- Only the closed orders Alpaca returned are matched, newest 10,000 at most. When more exist the panel warns that the oldest are not loaded, and a sell whose opening buy is older than that shows no P&L.
- Share transfers, splits and other corporate actions are not orders, so they are not matched.
- Fees and commissions are not included.
- Filters narrow the table and the export, but P&L is always computed over the whole history, so a filtered row shows the same P&L as an unfiltered one.

By default they go to `alpaca-trader/snapshots` under your data directory (`~/.local/share` on Linux, `~/Library/Application Support` on macOS, `%APPDATA%` on Windows). New files are readable by you only on Linux and macOS, since they hold account data. To change where they go, or to also take a snapshot whenever the app quits, edit the config file:

```toml
[export]
csv_snapshot_on_exit = true          # default: false
csv_snapshot_dir = "~/trading/logs"  # default: the directory above; ~ is expanded
```

The snapshot on exit is skipped when there are no positions and is announced once the terminal is restored. A second snapshot in the same second overwrites the first.

## Logging

Logs go to a daily-rotating file, never to the terminal (the TUI owns it). By default that is the platform log directory:

| OS | Default log directory |
|---|---|
| macOS | `~/Library/Logs/alpaca-trader/` |
| Linux | `~/.local/share/alpaca-trader/logs/` |
| Windows | `%LOCALAPPDATA%\alpaca-trader\logs\` |

To choose the file, level or format:

```bash
alpaca-trader --log-file ~/alpaca.log --log-level debug --log-format json
```

| Flag | Config key (`[app]`) | Notes |
|---|---|---|
| `--log-file PATH` | `log_file` | Written as `PATH.YYYY-MM-DD`, rotated daily, **the last 5 files are kept**. `~` is expanded in the config file. |
| `--log-level LEVEL` | `log_level` | `warn` and `error` apply to every crate; `info` and `debug` apply to the app's own crates. When unset, `RUST_LOG` applies, then the built-in default. |
| `--log-format FORMAT` | `log_format` | `json` writes one JSON object per line. |

An explicit level overrides `RUST_LOG`. Files in the default directory are never pruned. There is no size-based rotation.

## Shell completions

`alpaca-trader completions <SHELL>` prints a completion script to stdout for bash, zsh, fish, powershell or elvish. It completes the flags, their values (`--log-level`, `--log-format`, `--reset paper|live`) and `--log-file` paths. It needs no credentials or config.

| Shell | Install |
|---|---|
| bash | `alpaca-trader completions bash > ~/.local/share/bash-completion/completions/alpaca-trader` (needs `bash-completion` v2), or add `source <(alpaca-trader completions bash)` to `~/.bashrc` |
| zsh | `mkdir -p ~/.zsh/completions && alpaca-trader completions zsh > ~/.zsh/completions/_alpaca-trader`, then in `~/.zshrc` before `compinit`: `fpath=(~/.zsh/completions $fpath)` |
| fish | `alpaca-trader completions fish > ~/.config/fish/completions/alpaca-trader.fish` |
| PowerShell | add `alpaca-trader completions powershell \| Out-String \| Invoke-Expression` to your `$PROFILE` |

Open a new shell afterwards, and regenerate the script after upgrading so new flags show up.
