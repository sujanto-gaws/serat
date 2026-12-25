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
mod extractor_wire {
    //! The worker protocol's wire shape and the locator text the index stores
    //! (FR-BIN-06, FR-BIN-08; ADR-0024).

    use crate::extractor::{
        Block, BlockKind, CACHE_RECORD_VERSION, Cell, CellRange, Confinement, Done, Enforcement,
        ExtractorId, FailureKind, Format, Locator, Message, PROTOCOL_VERSION, cache_entry_path,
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
                }),
                r#"{"type":"done","blocks":2,"page_count":12,"needs_ocr":false,"truncated":false}"#,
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
            (FailureKind::ProtocolViolation, false, true),
        ] {
            assert_eq!(kind.worker_may_report(), worker, "{kind:?}");
            assert_eq!(kind.is_cacheable(), cacheable, "{kind:?}");
        }
    }
}
