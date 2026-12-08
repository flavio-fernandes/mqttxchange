//! Thin process boundary: parse CLI, call the library, map failure to exit 1.
#![forbid(unsafe_code)]
use clap::Parser;

fn main() -> std::process::ExitCode {
    match mqttxchange::cli::run(mqttxchange::cli::Cli::parse()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
