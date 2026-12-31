//! The command line of the D2 export. See README.md.

use std::path::Path;
use std::process::ExitCode;

use dataview_export::{Checked, Publish, check, export, publish, unmap};

const USAGE: &str = "usage:
  dataview-export export <vault> <private folder>
  dataview-export publish <private folder> <repository> [--reviewed <code>]
  dataview-export check <private folder> <file or folder to search>
  dataview-export unmap <private folder> <file.sq>";

fn warn(warning: Option<&String>) {
    if let Some(warning) = warning {
        println!("WARNING: {warning}");
    }
}

fn show(checked: &Checked) {
    println!("Private text found. Nothing was copied. (Do not paste this list anywhere.)");
    for hit in &checked.hits {
        let files: Vec<&str> = hit.files.iter().map(String::as_str).collect();
        let found: Vec<&str> = hit.found_in.iter().map(String::as_str).collect();
        println!(
            "  {}  in  {}  as  {}",
            hit.name,
            files.join(" "),
            found.join(", ")
        );
    }
    println!(
        "Judge each in judgements.txt. If it may be public: `keep <text>`, the text on the left.\n\
         If not, and it is a field name or number: `hide <word>`, the whole word on the right,\n\
         and run `export` again. If it stands in a file you wrote, remove it there."
    );
}

fn run(args: &[String]) -> Result<bool, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["export", vault, out] => {
            let summary = export(Path::new(vault), Path::new(out))?;
            print!("{}", summary.text());
            if summary.linked + summary.not_local + summary.unreadable > 0 {
                println!("WARNING: not everything was read. review.txt lists what was not.");
            }
            println!("Now read review.txt in {out}. Nothing has left this computer.");
            Ok(true)
        }
        ["publish", out, repo, rest @ ..] => {
            let reviewed = match rest {
                [] => None,
                ["--reviewed", code] => Some(*code),
                _ => return Err(USAGE.into()),
            };
            match publish(Path::new(out), Path::new(repo), reviewed)? {
                Publish::Hits(checked) => {
                    warn(checked.warning.as_ref());
                    show(&checked);
                    Ok(false)
                }
                Publish::Retired(files) => {
                    println!(
                        "Nothing was copied. These published copies belong to queries your vault no\n\
                         longer has. Remove each with `git rm bench/compat/dataview/<file>`, tell the\n\
                         test engineer the numbers, and run this again:\n  {}",
                        files.join("\n  ")
                    );
                    Ok(false)
                }
                Publish::Review {
                    review,
                    code,
                    warning,
                } => {
                    print!("{review}");
                    warn(warning.as_ref());
                    println!(
                        "\nNothing was copied. If all of the above may be public, run again with\n  \
                         --reviewed {code}"
                    );
                    Ok(false)
                }
                Publish::Done(files) => {
                    println!(
                        "{files} files written to bench/compat/dataview. Commit them yourself."
                    );
                    Ok(true)
                }
            }
        }
        ["check", out, what] => {
            let checked = check(Path::new(out), Path::new(what))?;
            warn(checked.warning.as_ref());
            if !checked.hits.is_empty() {
                show(&checked);
            } else if checked.warning.is_none() {
                println!("No unjudged private text found.");
            } else {
                println!("Nothing found among the names known. This is not a clean result.");
            }
            Ok(checked.hits.is_empty() && checked.warning.is_none())
        }
        ["unmap", out, file] => {
            print!("{}", unmap(Path::new(out), Path::new(file))?);
            Ok(true)
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}
