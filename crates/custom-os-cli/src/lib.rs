use std::ffi::OsString;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Runs the command-line interface with arguments that exclude the executable name.
///
/// # Errors
///
/// Returns an error when the first argument is not a supported command or option.
pub fn run_from<I>(args: I) -> Result<(), String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    match args.next().as_deref() {
        None => {
            print_help();
            Ok(())
        }
        Some(value) if value == "--help" || value == "-h" => {
            print_help();
            Ok(())
        }
        Some(value) if value == "--version" || value == "-V" => {
            println!("custom-os {VERSION}");
            Ok(())
        }
        Some(value) => Err(format!(
            "unknown command: {}; run `custom-os --help`",
            value.to_string_lossy()
        )),
    }
}

fn print_help() {
    println!("custom-os {VERSION}");
    println!("A modular framework for building bootable research operating systems.");
    println!();
    println!("Usage: custom-os [OPTIONS] <COMMAND>");
    println!();
    println!("Options:");
    println!("  -h, --help       Print help");
    println!("  -V, --version    Print version");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_commands() {
        let result = run_from([OsString::from("unknown")]);
        assert!(result.unwrap_err().contains("unknown command"));
    }
}
