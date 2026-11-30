//! Shell completion script generation for the `alpaca-trader` binary.
use std::io::Write;

use clap::Command;

pub use clap_complete::Shell;

/// Name the completion scripts register against: the installed executable,
/// which differs from the package name clap derives its command name from.
pub const BIN_NAME: &str = "alpaca-trader";

/// Write the completion script for `shell` to `out`.
///
/// `cmd` is the clap command describing the CLI (flags, values, subcommands),
/// normally `Args::command()`.
pub fn write_completions(shell: Shell, cmd: &mut Command, out: &mut dyn Write) {
    clap_complete::generate(shell, cmd, BIN_NAME, out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{Arg, ArgAction};

    fn sample_command() -> Command {
        Command::new("alpaca-trader-rs")
            .arg(Arg::new("paper").long("paper").action(ArgAction::SetTrue))
            .subcommand(Command::new("completions"))
    }

    fn script(shell: Shell) -> String {
        let mut out = Vec::new();
        write_completions(shell, &mut sample_command(), &mut out);
        String::from_utf8(out).expect("completion scripts are UTF-8")
    }

    #[test]
    fn every_shell_produces_a_script_mentioning_the_flags_and_subcommand() {
        for shell in [
            Shell::Bash,
            Shell::Zsh,
            Shell::Fish,
            Shell::PowerShell,
            Shell::Elvish,
        ] {
            let text = script(shell);
            assert!(!text.is_empty(), "{shell} produced no output");
            assert!(text.contains("paper"), "{shell} script lacks --paper");
            assert!(
                text.contains("completions"),
                "{shell} script lacks the subcommand"
            );
        }
    }

    #[test]
    fn scripts_register_against_the_installed_binary_name() {
        // Not the clap command name ("alpaca-trader-rs").
        assert!(script(Shell::Bash).contains("alpaca-trader"));
        assert!(script(Shell::Zsh).starts_with("#compdef alpaca-trader"));
        assert!(script(Shell::Fish).contains("-c alpaca-trader "));
        assert!(
            !script(Shell::Zsh).starts_with("#compdef alpaca-trader-rs"),
            "must use BIN_NAME, not the package-derived command name"
        );
    }
}
