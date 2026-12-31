//! `refused-values <vault folder>`: see README.md. Every message here is a literal, so
//! that no path or vault text can reach the terminal (task #381).

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use refused_values::{count, silence_panics};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

/// PowerShell 5.1 passes `"C:\my vault\"` as `C:\my vault"`. A folder that does exist
/// under the name as given is left alone.
fn without_stray_quote(root: OsString) -> OsString {
    match root.to_str() {
        Some(text) if text.ends_with('"') && !Path::new(text).is_dir() => {
            text.trim_end_matches('"').into()
        }
        _ => root,
    }
}

fn main() -> ExitCode {
    silence_panics();
    let mut args = std::env::args_os().skip(1);
    let (Some(root), None) = (args.next(), args.next()) else {
        eprintln!("usage: refused-values <vault folder>   (one folder, in quotes)");
        return ExitCode::FAILURE;
    };
    let Ok(vault) = Vault::open(without_stray_quote(root)) else {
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
