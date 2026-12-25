//! What every extraction worker shares (ADR-0004, ADR-0024). So far that is the
//! sandbox of the task #244 spike; no format is extracted until #257.
//!
//! Serves: NFR-SEC-03, NFR-REL-03, FR-BIN-07. Design:
//! docs/03-design/extraction-sandbox.md.

#[path = "../../../contracts/extractor.rs"]
pub mod contract;

pub mod sandbox;
