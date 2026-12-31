//! The test child's protocol side: a worker that keeps the contract, and every way of
//! breaking it that the supervisor's tests need.

use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serat_extract_worker::contract::{
    Block, BlockKind, CellRange, Confinement, DocumentMeta, Done, EXIT_FAILED, Enforcement,
    ExtractorId, FailureKind, Format, Locator, MAX_AUTHOR_BYTES, MAX_TITLE_BYTES, Message,
    PROTOCOL_VERSION, Request,
};
use serat_extract_worker::sandbox::confine;
use serat_extract_worker::versions::EXTRACTOR_VERSIONS;

/// `None` if run under the spike's own name.
pub fn run_if_linked() -> Option<ExitCode> {
    let link = PathBuf::from(std::env::args_os().next()?);
    let name = link.file_stem()?.to_str()?.strip_prefix("serat-extract-")?;
    let format = Format::ALL.into_iter().find(|f| f.as_str() == name)?;
    let dir = link.parent()?;
    let mode = dir.file_name()?.to_str()?;
    Some(serve(mode, format, dir).unwrap_or(ExitCode::FAILURE))
}

fn say(message: &Message) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    let mut out = io::stdout().lock();
    out.write_all(&line)?;
    out.flush()
}

fn fail(kind: FailureKind) -> io::Result<ExitCode> {
    say(&Message::Failed {
        kind,
        detail: String::new(),
    })?;
    Ok(ExitCode::from(EXIT_FAILED as u8))
}

fn hang() -> ! {
    loop {
        std::hint::spin_loop();
    }
}

/// The system call the sandbox kills for.
fn forbidden() {
    drop(std::fs::File::open("/proc/self/status"));
}

fn block(format: Format, n: u32, text: String) -> Block {
    let row = CellRange {
        first_col: 1,
        first_row: n,
        last_col: 1,
        last_row: n,
    };
    let locator = match format {
        Format::Pdf => Locator::Page { page: n },
        Format::Pptx => Locator::Slide { slide: n },
        Format::Csv => Locator::Cells {
            sheet: None,
            range: row,
        },
        Format::Xlsx => Locator::Cells {
            sheet: Some("Data".to_owned()),
            range: row,
        },
        Format::Docx | Format::Epub | Format::Eml => Locator::Section { section: n },
    };
    Block {
        kind: if n == 1 {
            BlockKind::Heading { level: 1 }
        } else {
            BlockKind::Para
        },
        text,
        locator,
        heading_path: Vec::new(),
        rows: Vec::new(),
    }
}

/// Metadata as a worker may send it, and as it may not.
fn meta(mode: &str) -> Option<DocumentMeta> {
    let mut meta = DocumentMeta {
        title: Some("A title".to_owned()),
        author: Some("An author".to_owned()),
        created: Some("2026-01-02".to_owned()),
        modified: None,
    };
    match mode {
        "meta" => {}
        "long-title" => meta.title = Some("x".repeat(MAX_TITLE_BYTES + 1)),
        "control-title" => meta.title = Some("two\nlines".to_owned()),
        "long-author" => meta.author = Some("x".repeat(MAX_AUTHOR_BYTES + 1)),
        "bad-date" => meta.created = Some("2026-02-30".to_owned()),
        _ => return None,
    }
    Some(meta)
}

fn serve(mode: &str, format: Format, dir: &Path) -> io::Result<ExitCode> {
    let mut request = String::new();
    io::stdin().lock().read_line(&mut request)?;
    let request: Request = serde_json::from_str(&request)?;
    let mut hello = Message::Hello {
        protocol: PROTOCOL_VERSION,
        extractor: ExtractorId {
            format,
            version: EXTRACTOR_VERSIONS[format as usize],
        },
        confinement: Confinement {
            network: Enforcement::Os,
        },
    };

    // Before any confinement.
    match mode {
        "silent" => hang(),
        "crash-early" => std::process::abort(),
        "early-block" => say(&Message::Block(block(format, 1, "early".to_owned())))?,
        "unconfinable" => return fail(FailureKind::ConfinementUnavailable),
        // Too long, and naming a folder of this machine.
        "unconfinable-path" => {
            say(&Message::Failed {
                kind: FailureKind::ConfinementUnavailable,
                detail: format!("no rule for {}{}", dir.display(), "\u{e9}".repeat(600)),
            })?;
            return Ok(ExitCode::from(EXIT_FAILED as u8));
        }
        // Too long, and naming no path.
        "unconfinable-long" => {
            say(&Message::Failed {
                kind: FailureKind::ConfinementUnavailable,
                detail: format!("x{}", "\u{e9}".repeat(600)),
            })?;
            return Ok(ExitCode::from(EXIT_FAILED as u8));
        }
        "slow-hello" => std::thread::sleep(Duration::from_millis(500)),
        // Stays unconfined, so it can record how much it was sent.
        "link-only" | "wrong-protocol" | "wrong-extractor" => {
            if let Message::Hello {
                protocol,
                extractor,
                confinement,
            } = &mut hello
            {
                match mode {
                    "link-only" => confinement.network = Enforcement::LinkOnly,
                    "wrong-protocol" => *protocol += 1,
                    _ => extractor.version += 1,
                }
            }
            say(&hello)?;
            let sent = io::copy(&mut io::stdin().lock(), &mut io::sink())?;
            std::fs::write(dir.join("received"), sent.to_string())?;
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }
    if confine(request.limits.memory_bytes).is_err() {
        return fail(FailureKind::ConfinementUnavailable);
    }
    if mode == "sigsys-early" {
        forbidden();
    }
    say(&hello)?;

    let mut input = Vec::new();
    io::stdin().lock().read_to_end(&mut input)?;
    if input.len() as u64 != request.input_bytes
        || blake3::hash(&input).to_hex().as_str() != request.hash
    {
        return fail(FailureKind::ContentChanged);
    }
    match mode {
        "malformed" => return fail(FailureKind::Malformed),
        "claims-verdict" => return fail(FailureKind::TimedOut),
        // Says so after the fact, and only about a file that asks for it.
        "late-unconfinable" if input.starts_with(b"lie") => {
            return fail(FailureKind::ConfinementUnavailable);
        }
        "sigsys" => forbidden(),
        "crash" => std::process::abort(),
        "hang" => hang(),
        "allocate" => {
            let cap = usize::try_from(request.limits.memory_bytes).unwrap_or(usize::MAX);
            std::hint::black_box(vec![1u8; cap]);
        }
        "garbage" => {
            io::stdout().write_all(b"not a message\n")?;
            hang();
        }
        "long-line" => {
            io::stdout().write_all(&vec![b'x'; 2 * 1024 * 1024])?;
            hang();
        }
        _ => {}
    }

    // One block for each line of the input.
    let text = String::from_utf8_lossy(&input);
    let mut blocks = 0;
    for (n, line) in (1..).zip(text.lines()) {
        let mut block = block(format, n, line.to_owned());
        if mode == "bad-block" {
            block.locator = Locator::Page { page: 0 };
        }
        say(&Message::Block(block))?;
        blocks = n;
        match mode {
            "half" => hang(),
            "fail-late" => return fail(FailureKind::Malformed),
            _ => {}
        }
    }
    if mode == "no-terminal" {
        return Ok(ExitCode::SUCCESS);
    }
    say(&Message::Done(Done {
        blocks: blocks + u32::from(mode == "wrong-count"),
        page_count: Some(blocks),
        needs_ocr: false,
        truncated: mode == "truncated",
        meta: meta(mode),
    }))?;
    Ok(ExitCode::SUCCESS)
}
