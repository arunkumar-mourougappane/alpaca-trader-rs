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
