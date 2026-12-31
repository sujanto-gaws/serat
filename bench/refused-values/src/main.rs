//! `refused-values <vault folder>`: see README.md. Every message here is a literal, so
//! that no path or vault text can reach the terminal (task #381).

use std::process::ExitCode;

use refused_values::{count, silence_panics};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

fn main() -> ExitCode {
    silence_panics();
    let mut args = std::env::args_os().skip(1);
    let (Some(root), None) = (args.next(), args.next()) else {
        eprintln!("usage: refused-values <vault folder>   (one folder, in quotes)");
        return ExitCode::FAILURE;
    };
    let Ok(vault) = Vault::open(&root) else {
        eprintln!("The vault folder could not be opened.");
        return ExitCode::FAILURE;
    };
    let Ok(counts) = count(&vault, &CommonMarkParser::new()) else {
        eprintln!("The vault folder could not be listed.");
        return ExitCode::FAILURE;
    };
    print!("{counts}");
    ExitCode::SUCCESS
}
