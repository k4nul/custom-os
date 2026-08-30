mod cli;
mod commands;
mod module_resolution;
mod project;

use std::ffi::OsString;

use clap::Parser;

pub use cli::Cli;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Parses and runs the command-line interface with arguments that exclude the
/// executable name.
///
/// # Errors
///
/// Returns an error when argument parsing or the selected command fails.
pub fn run_from<I>(arguments: I) -> Result<(), String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut command_line = vec![OsString::from("custom-os")];
    command_line.extend(arguments);
    let cli = Cli::try_parse_from(command_line).map_err(|error| error.to_string())?;
    commands::execute(cli)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_commands() {
        let result = run_from([OsString::from("unknown")]);
        assert!(result.unwrap_err().contains("unrecognized subcommand"));
    }

    #[test]
    fn accepts_version_flag() {
        let cli = Cli::try_parse_from(["custom-os", "--version"]);
        let error = cli.unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion);
    }
}
