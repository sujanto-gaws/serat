//! The DOCX worker: one file on stdin, blocks on stdout (`contracts/extractor.rs`).

#![forbid(unsafe_code)]

use std::process::ExitCode;

use serat_extract_worker::contract::Format;
use serat_extract_worker::{docx, worker};

fn main() -> ExitCode {
    worker::serve(Format::Docx, docx::extract)
}
