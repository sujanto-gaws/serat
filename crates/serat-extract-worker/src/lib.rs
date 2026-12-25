//! What every extraction worker shares (ADR-0004, ADR-0024): the sandbox of the task
//! #244 spike and the protocol loop; and one module per format: PDF, CSV,
//! DOCX, XLSX, PPTX, EPUB and EML.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07, NFR-SEC-03, NFR-REL-03. Design:
//! docs/03-design/extraction-sandbox.md.

#[path = "../../../contracts/extractor.rs"]
pub mod contract;

pub mod csv;
pub mod docx;
pub mod eml;
mod entities;
pub mod epub;
mod grid;
mod html;
mod ooxml;
pub mod pdf;
pub mod pptx;
pub mod sandbox;
pub mod worker;
pub mod xlsx;

/// The supervisor's version list, so a worker's `Hello` cannot drift from it.
#[path = "../../serat-extract/src/versions.rs"]
pub mod versions;
