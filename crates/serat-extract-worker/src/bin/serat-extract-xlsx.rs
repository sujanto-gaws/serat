//! The XLSX worker: one file on stdin, blocks on stdout (`contracts/extractor.rs`).

#![forbid(unsafe_code)]

use std::process::ExitCode;

use serat_extract_worker::contract::Format;
use serat_extract_worker::{worker, xlsx};

fn main() -> ExitCode {
    worker::serve(Format::Xlsx, xlsx::extract)
}
