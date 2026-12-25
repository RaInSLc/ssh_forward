mod cli;
mod commands;
mod lifecycle;

use std::process::ExitCode;

use clap::Parser;

fn main() -> ExitCode {
    ssh_forward_ssh::dispatch_ssh_helper();
    match commands::run(cli::Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}
