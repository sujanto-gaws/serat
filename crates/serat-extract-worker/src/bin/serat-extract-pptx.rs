//! The PPTX worker: one file on stdin, blocks on stdout (`contracts/extractor.rs`).

#![forbid(unsafe_code)]

use std::process::ExitCode;

use serat_extract_worker::contract::Format;
use serat_extract_worker::{pptx, worker};

fn main() -> ExitCode {
    worker::serve(Format::Pptx, pptx::extract)
}
