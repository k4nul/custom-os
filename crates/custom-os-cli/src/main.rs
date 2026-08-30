use std::process::ExitCode;

fn main() -> ExitCode {
    match custom_os_cli::run_from(std::env::args_os().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
