use std::process;

use clap::Parser;

use paperlit::cli::{run, Cli};
use paperlit::error;

fn main() {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => process::exit(0),
        Err(err) => {
            eprintln!("paperlit: {err:#}");
            process::exit(error::exit_code(&err));
        }
    }
}
