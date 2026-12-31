//! The command line of the D2 export. See README.md.

use std::path::Path;
use std::process::ExitCode;

use dataview_export::{Hit, Publish, check, export, publish, unmap};

const USAGE: &str = "usage:
  dataview-export export <vault> <output folder>
  dataview-export publish <output folder> <repository> [--reviewed <code>]
  dataview-export check <output folder> <file or folder to search>
  dataview-export unmap <output folder> <file.sq>";

fn show(hits: &[Hit]) {
    println!("Private text found. Nothing was copied. (Do not paste this list anywhere.)");
    for hit in hits {
        println!("  {}  in  {}", hit.name, hit.files.join(" "));
    }
    println!(
        "Judge each in judgements.txt: `keep <text>` if it is not a leak, or\n\
         `hide <text>` and run `export` again."
    );
}

fn run(args: &[String]) -> Result<bool, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["export", vault, out] => {
            let summary = export(Path::new(vault), Path::new(out))?;
            print!("{}", summary.text());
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
                Publish::Hits(hits) => {
                    show(&hits);
                    Ok(false)
                }
                Publish::Review { review, code } => {
                    print!("{review}");
                    println!(
                        "\nNothing was copied. If all of the above may be public, run again with\n  \
                         --reviewed {code}"
                    );
                    Ok(false)
                }
                Publish::Done(files) => {
                    println!(
                        "{files} files copied to bench/compat/dataview. Commit them yourself."
                    );
                    Ok(true)
                }
            }
        }
        ["check", out, what] => {
            let hits = check(Path::new(out), Path::new(what))?;
            if hits.is_empty() {
                println!("No unjudged private text found.");
            } else {
                show(&hits);
            }
            Ok(hits.is_empty())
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
