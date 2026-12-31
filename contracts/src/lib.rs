//! The repo-ready IPC contract, compiled.
//!
//! The contract itself is `contracts/ipc.rs`, one directory up, so that the path
//! named throughout `docs/03-design/architecture.md` stays the path the file is
//! at. This crate is the thin wrapper that makes the workspace build it and run
//! its `ts-rs` export, so a break is a failed test rather than a discovery made
//! by whoever includes it next.
//!
//! Generate the TypeScript with:
//!
//! ```sh
//! TS_RS_EXPORT_DIR=../app/src/ipc/generated cargo test -p serat-contracts
//! ```
//!
//! `contracts/extractor.rs` is compiled here for the same reason. It generates no
//! TypeScript: the webview never sees the worker protocol.

#[path = "../ipc.rs"]
pub mod ipc;

#[path = "../extractor.rs"]
pub mod extractor;

#[cfg(test)]
mod wire {
    //! Wire-shape tests for contract changes made ahead of their implementation.

    use crate::ipc::{IndexState, OpeningReason};

    /// Task #115: `Opening` gained an optional `reason`. The unit-shaped
    /// `{"kind":"opening"}` that every existing sender and receiver uses must stay
    /// valid in both directions, or the contract change is a breaking one.
    #[test]
    fn opening_without_a_reason_keeps_its_old_wire_shape() {
        let bare = IndexState::Opening { reason: None };
        assert_eq!(
            serde_json::from_str::<IndexState>(r#"{"kind":"opening"}"#).expect("parses"),
            bare
        );
        assert_eq!(
            serde_json::to_string(&bare).expect("serialises"),
            r#"{"kind":"opening"}"#
        );
    }

    #[test]
    fn opening_with_a_reason_round_trips() {
        let waiting = IndexState::Opening {
            reason: Some(OpeningReason::PreviousIndexStillClosing),
        };
        let json = serde_json::to_string(&waiting).expect("serialises");
        assert_eq!(
            json,
            r#"{"kind":"opening","reason":"previous_index_still_closing"}"#
        );
        assert_eq!(
            serde_json::from_str::<IndexState>(&json).expect("parses"),
            waiting
        );
    }
}

#[cfg(test)]
mod types_wire {
    //! Tasks #365 and #370: the shapes the front end is written against before
    //! serat-app sends them (FR-EDT-05, FR-STR-01).

    use crate::ipc::{
        DeclaredKind, NoteWarnings, TypeCheck, TypeDeclaration, TypeField, TypeRegistry,
        TypeWarning,
    };

    #[test]
    fn a_registry_has_one_wire_shape() {
        let registry = TypeRegistry {
            types: vec![TypeDeclaration {
                name: "project".to_owned(),
                fields: vec![TypeField {
                    name: "due".to_owned(),
                    kind: DeclaredKind::Date,
                    list: false,
                    required: true,
                    values: None,
                    default: None,
                }],
            }],
            truncated: false,
        };
        assert_eq!(
            serde_json::to_string(&registry).expect("serialises"),
            r#"{"types":[{"name":"project","fields":[{"name":"due","kind":"date","list":false,"required":true,"values":null,"default":null}]}],"truncated":false}"#
        );
    }

    #[test]
    fn note_warnings_have_one_wire_shape() {
        let answer = NoteWarnings {
            indexed_hash: "ab".to_owned(),
            type_name: Some("project".to_owned()),
            check: TypeCheck::Checked,
            warnings: vec![TypeWarning::NotCoercible {
                field: "due".to_owned(),
                value: "soon".to_owned(),
                expected: DeclaredKind::Date,
            }],
            total: 1,
        };
        assert_eq!(
            serde_json::to_string(&answer).expect("serialises"),
            r#"{"indexed_hash":"ab","type_name":"project","check":{"kind":"checked"},"warnings":[{"kind":"not_coercible","field":"due","value":"soon","expected":"date"}],"total":1}"#
        );
    }
}

#[cfg(test)]
mod extractor_wire {
    //! The worker protocol's wire shape and the locator text the index stores
    //! (FR-BIN-06, FR-BIN-08; ADR-0024).

    use crate::extractor::{
        BadBlock, Block, BlockKind, CACHE_RECORD_VERSION, CacheHeader, Cell, CellRange,
        Confinement, DocumentMeta, Done, Enforcement, ExtractorId, FailureKind, Format, Limits,
        Locator, MAX_BLOCK_TEXT_BYTES, MAX_ROWS_PER_BLOCK, Message, PROTOCOL_VERSION, Request,
        cache_entry_path,
    };

    fn range(first_col: u32, first_row: u32, last_col: u32, last_row: u32) -> CellRange {
        CellRange {
            first_col,
            first_row,
            last_col,
            last_row,
        }
    }

    #[test]
    fn locators_have_one_text_form_and_read_back() {
        let sheet = |name: &str, range| Locator::Cells {
            sheet: Some(name.to_owned()),
            range,
        };
        for (locator, text) in [
            (Locator::Page { page: 12 }, "p:12"),
            (Locator::Slide { slide: 7 }, "s:7"),
            (Locator::Section { section: 0 }, "sec:0"),
            (sheet("Sales", range(1, 1, 4, 20)), "Sales!A1:D20"),
            (sheet("a!b", range(26, 1, 27, 2)), "a!b!Z1:AA2"),
            (sheet("p:1", range(1, 1, 1, 1)), "p:1!A1:A1"),
            (
                Locator::Cells {
                    sheet: None,
                    range: range(702, 1, 16_384, 1_048_576),
                },
                "ZZ1:XFD1048576",
            ),
        ] {
            assert_eq!(locator.to_string(), text);
            assert_eq!(text.parse::<Locator>(), Ok(locator));
        }
    }

    #[test]
    fn a_malformed_locator_is_refused() {
        for text in [
            "",
            "p:",
            "p:0",
            "p:+1",
            "p:-1",
            "p:012",
            "sec:00",
            "A01:B2",
            "s:x",
            "A1",
            "A0:B1",
            "B1:A1",
            "A2:A1",
            "a1:b2",
            "Sales!",
            "Sales!p:1",
            "AAAAAAAAAAAA1:B1",
            "p:99999999999",
        ] {
            assert!(text.parse::<Locator>().is_err(), "{text:?} was accepted");
        }
    }

    #[test]
    fn the_wire_shape_is_pinned() {
        let extractor = ExtractorId {
            format: Format::Pdf,
            version: 3,
        };
        for (message, json) in [
            (
                Message::Hello {
                    protocol: PROTOCOL_VERSION,
                    extractor,
                    confinement: Confinement {
                        network: Enforcement::Os,
                    },
                },
                r#"{"type":"hello","protocol":1,"extractor":{"format":"pdf","version":3},"confinement":{"network":"os"}}"#,
            ),
            (
                Message::Block(Block {
                    kind: BlockKind::Heading { level: 2 },
                    text: "Terms\nand more".to_owned(),
                    locator: Locator::Page { page: 12 },
                    heading_path: Vec::new(),
                    rows: Vec::new(),
                }),
                r#"{"type":"block","kind":{"name":"heading","level":2},"text":"Terms\nand more","locator":{"at":"page","page":12}}"#,
            ),
            (
                Message::Block(Block {
                    kind: BlockKind::Table,
                    text: "a\t1".to_owned(),
                    locator: Locator::Cells {
                        sheet: None,
                        range: range(1, 1, 3, 1),
                    },
                    heading_path: Vec::new(),
                    rows: vec![vec![
                        Cell::Text("a".to_owned()),
                        Cell::Number(1.5),
                        Cell::Empty,
                    ]],
                }),
                r#"{"type":"block","kind":{"name":"table"},"text":"a\t1","locator":{"at":"cells","sheet":null,"range":{"first_col":1,"first_row":1,"last_col":3,"last_row":1}},"rows":[[{"t":"text","v":"a"},{"t":"number","v":1.5},{"t":"empty"}]]}"#,
            ),
            (
                Message::Done(Done {
                    blocks: 2,
                    page_count: Some(12),
                    needs_ocr: false,
                    truncated: false,
                    meta: None,
                }),
                r#"{"type":"done","blocks":2,"page_count":12,"needs_ocr":false,"truncated":false}"#,
            ),
            (
                Message::Done(Done {
                    blocks: 2,
                    page_count: None,
                    needs_ocr: false,
                    truncated: false,
                    meta: Some(DocumentMeta {
                        title: Some("Terms".to_owned()),
                        author: Some("A; B".to_owned()),
                        created: Some("2026-01-02".to_owned()),
                        modified: None,
                    }),
                }),
                r#"{"type":"done","blocks":2,"page_count":null,"needs_ocr":false,"truncated":false,"meta":{"title":"Terms","author":"A; B","created":"2026-01-02"}}"#,
            ),
            (
                Message::Failed {
                    kind: FailureKind::Encrypted,
                    detail: String::new(),
                },
                r#"{"type":"failed","kind":"encrypted","detail":""}"#,
            ),
        ] {
            let written = serde_json::to_string(&message).expect("serialises");
            assert_eq!(written, json);
            assert!(!written.contains('\n'), "one message is one line");
            assert_eq!(
                serde_json::from_str::<Message>(json).expect("parses"),
                message
            );
        }
    }

    /// The worker is told a length and a hash, never where the file is (NFR-SEC-03).
    #[test]
    fn a_request_is_one_line_and_names_no_path() {
        let request = Request {
            protocol: PROTOCOL_VERSION,
            input_bytes: 200,
            hash: "ab".repeat(32),
            limits: Limits::default(),
        };
        let written = serde_json::to_string(&request).expect("serialises");
        let json = format!(
            r#"{{"protocol":1,"input_bytes":200,"hash":"{}","limits":{{"wall_clock_ms":60000,"memory_bytes":536870912,"max_input_bytes":134217728,"max_blocks":100000,"max_text_bytes":67108864,"max_stream_bytes":268435456}}}}"#,
            request.hash
        );
        assert_eq!(written, json);
        assert_eq!(
            serde_json::from_str::<Request>(&json).expect("parses"),
            request
        );
    }

    #[test]
    fn a_format_has_one_name_on_the_wire_and_in_paths() {
        for format in Format::ALL {
            assert_eq!(
                serde_json::to_string(&format).expect("serialises"),
                format!("\"{}\"", format.as_str())
            );
        }
    }

    #[test]
    fn the_cache_key_is_hash_and_version_and_admits_nothing_else() {
        let id = |version| ExtractorId {
            format: Format::Pdf,
            version,
        };
        let hash = "ab".repeat(32);
        let path = cache_entry_path(id(3), &hash).expect("a valid hash");
        assert_eq!(
            path,
            format!("v{CACHE_RECORD_VERSION}/pdf-3/ab/{hash}.ndjson")
        );
        assert_ne!(cache_entry_path(id(4), &hash), Some(path));

        for bad in ["", "../../note.md", &"AB".repeat(32), &"é".repeat(32)] {
            assert_eq!(cache_entry_path(id(3), bad), None, "{bad:?}");
        }
    }

    /// A worker must not be able to claim a supervisor verdict, and a verdict about the
    /// machine must not be remembered against the file.
    #[test]
    fn failure_kinds_are_split_as_the_contract_says() {
        for (kind, worker, cacheable) in [
            (FailureKind::Malformed, true, true),
            (FailureKind::Encrypted, true, true),
            (FailureKind::Unsupported, true, true),
            (FailureKind::TooLarge, true, true),
            (FailureKind::ContentChanged, true, false),
            (FailureKind::Io, true, false),
            (FailureKind::ConfinementUnavailable, true, false),
            (FailureKind::TimedOut, false, true),
            (FailureKind::MemoryExceeded, false, true),
            (FailureKind::Crashed, false, true),
            (FailureKind::SandboxViolation, false, true),
            (FailureKind::ProtocolViolation, false, true),
        ] {
            assert_eq!(kind.worker_may_report(), worker, "{kind:?}");
            assert_eq!(kind.is_cacheable(true), cacheable, "{kind:?}");
            // Before an accepted `Hello` only the file's size can be at fault.
            assert_eq!(
                kind.is_cacheable(false),
                kind == FailureKind::TooLarge,
                "{kind:?}"
            );
        }
    }

    fn block(kind: BlockKind, locator: Locator) -> Block {
        Block {
            kind,
            text: "x".to_owned(),
            locator,
            heading_path: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Each of these deserialises, so only the check stands between it and the writer.
    #[test]
    fn a_hostile_block_fails_the_check() {
        let page = |page| Locator::Page { page };
        let cells = |sheet: Option<&str>, range| Locator::Cells {
            sheet: sheet.map(str::to_owned),
            range,
        };
        let para = |locator| block(BlockKind::Para, locator);

        assert_eq!(para(page(1)).check(Format::Pdf), Ok(()));
        for (bad, format) in [
            (para(page(0)), Format::Pdf),
            (para(page(1)), Format::Pptx),
            (para(Locator::Slide { slide: 0 }), Format::Pptx),
            (para(Locator::Section { section: 0 }), Format::Eml),
            (para(cells(None, range(2, 1, 1, 1))), Format::Csv),
            (para(cells(None, range(1, 2, 1, 1))), Format::Csv),
            (para(cells(None, range(0, 1, 1, 1))), Format::Csv),
            (para(cells(Some("S"), range(1, 1, 1, 1))), Format::Csv),
            (para(cells(None, range(1, 1, 1, 1))), Format::Xlsx),
            (para(cells(Some(""), range(1, 1, 1, 1))), Format::Xlsx),
        ] {
            assert_eq!(bad.check(format), Err(BadBlock::Locator), "{bad:?}");
        }

        for level in [0, 7, 9] {
            assert_eq!(
                block(BlockKind::Heading { level }, page(1)).check(Format::Pdf),
                Err(BadBlock::HeadingLevel)
            );
        }

        let mut long = para(page(1));
        long.text = "x".repeat(MAX_BLOCK_TEXT_BYTES);
        assert_eq!(long.check(Format::Pdf), Ok(()));
        long.text.push('x');
        assert_eq!(long.check(Format::Pdf), Err(BadBlock::TextTooLong));

        let sheet = |rows: usize, width: usize, height: u32| {
            let mut sheet = block(BlockKind::Table, cells(None, range(1, 1, 2, height)));
            sheet.rows = vec![vec![Cell::Empty; width]; rows];
            sheet.check(Format::Csv)
        };
        assert_eq!(sheet(MAX_ROWS_PER_BLOCK, 2, 50), Ok(()));
        assert_eq!(sheet(2, 1, 2), Ok(()), "trailing empty cells left out");
        assert_eq!(sheet(MAX_ROWS_PER_BLOCK + 1, 2, 51), Err(BadBlock::Rows));
        assert_eq!(sheet(2, 2, 3), Err(BadBlock::Rows));
        assert_eq!(sheet(2, 3, 2), Err(BadBlock::Rows));
        let mut not_a_sheet = para(page(1));
        not_a_sheet.rows = vec![vec![Cell::Empty]];
        assert_eq!(not_a_sheet.check(Format::Pdf), Err(BadBlock::Rows));
    }

    #[test]
    fn every_string_from_the_document_counts_as_text() {
        let mut sheet = block(
            BlockKind::Table,
            Locator::Cells {
                sheet: Some("abc".to_owned()),
                range: range(1, 1, 2, 1),
            },
        );
        sheet.heading_path = vec!["12345".to_owned()];
        sheet.rows = vec![vec![Cell::Text("1234567".to_owned()), Cell::Number(1.0)]];
        assert_eq!(sheet.text_bytes(), 1 + 3 + 5 + 7);
    }

    #[test]
    fn a_cached_verdict_shaped_by_a_limit_does_not_outlive_the_limit() {
        let old = Limits::default();
        let raised = Limits {
            wall_clock_ms: old.wall_clock_ms * 2,
            ..old
        };
        let header = |attempts| CacheHeader {
            record: CACHE_RECORD_VERSION,
            extractor: ExtractorId {
                format: Format::Pdf,
                version: 1,
            },
            hash: "ab".repeat(32),
            extracted_at: 0,
            limits: old,
            attempts,
        };
        let failed = |kind| Message::Failed {
            kind,
            detail: String::new(),
        };
        let done = |truncated| {
            Message::Done(Done {
                blocks: 0,
                page_count: None,
                needs_ocr: false,
                truncated,
                meta: None,
            })
        };

        // (last message, serves under the same limits, serves under others)
        for (terminal, same, other) in [
            (done(false), true, true),
            (done(true), true, false),
            (failed(FailureKind::Malformed), true, true),
            (failed(FailureKind::ProtocolViolation), true, true),
            (failed(FailureKind::SandboxViolation), true, true),
            (failed(FailureKind::TooLarge), true, false),
            (failed(FailureKind::MemoryExceeded), true, false),
            (failed(FailureKind::Crashed), true, false),
            (failed(FailureKind::TimedOut), false, false),
            (failed(FailureKind::Io), false, false),
        ] {
            assert_eq!(header(1).serves(&terminal, &old), same, "{terminal:?}");
            assert_eq!(header(1).serves(&terminal, &raised), other, "{terminal:?}");
        }
        let timed_out = failed(FailureKind::TimedOut);
        assert!(header(2).serves(&timed_out, &old), "one retry, not a loop");
        assert!(!header(2).serves(&timed_out, &raised));
    }
}
