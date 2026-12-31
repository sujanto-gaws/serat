// The version of each extractor (ADR-0024 decision 2). One list for both sides: the
// supervisor expects these and `serat-extract-worker` takes this file with `#[path]`,
// so a worker's `Hello` and the registry cannot drift apart in one build.
//
// Bump a format's number whenever any input could now give different output, including
// through a library upgrade or a change to the sandbox's allow-list (ADR-0024
// Amendment 1 §2). `a_changed_allow_list_requires_a_look_at_every_extractor_version`, in the
// worker crate, fails on an allow-list change until this list has been looked at.

/// The versions, in [`Format::ALL`](crate::contract::Format::ALL) order: PDF, CSV,
/// DOCX, XLSX, PPTX, EPUB, EML. PDF 1 is `lopdf` 0.48 (#257); 2 sends
/// `Done::meta` (#287). CSV 1 is the `csv` 1.4 reader (#292).
/// EML 1 decodes charsets with `encoding_rs` 0.8 (#324).
/// XLSX 1 is `zip` 9.10 and `quick-xml` 0.41 (#314),
/// as are PPTX 1 (#320) and EPUB 1 (#323). XLSX 2 gives every sheet its own name (#383).
pub const EXTRACTOR_VERSIONS: [u32; 7] = [2, 1, 1, 2, 1, 1, 1];
