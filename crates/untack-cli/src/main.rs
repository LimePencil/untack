use clap::Parser;
use serde_json::json;
use std::{
    io::{self, Write},
    process::ExitCode,
};

use args::Cli;

mod args;
mod cache;
mod canonical;
mod commands;
mod images;
mod input;
mod named_range;
mod output;
mod session;

fn failure(code: &str, message: &str) -> ExitCode {
    let mut stderr = io::stderr().lock();
    let _ = serde_json::to_writer(
        &mut stderr,
        &json!({ "error": { "code": code, "message": message } }),
    );
    let _ = stderr.write_all(b"\n");
    ExitCode::from(1)
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) =>
        {
            let _ = error.print();
            return ExitCode::SUCCESS;
        }
        Err(error) => return failure("invalid_arguments", &error.to_string()),
    };
    match commands::run(cli) {
        Ok(commands::CommandOutput::Written(status)) => ExitCode::from(status),
        Ok(commands::CommandOutput::Bytes(bytes, status)) => {
            if let Err(error) = io::stdout().lock().write_all(&bytes) {
                return failure("stdout_io", &error.to_string());
            }
            ExitCode::from(status)
        }
        Err((code, message)) => failure(&code, &message),
    }
}
