//! `Done::meta` as the supervisor checks it (ADR-0024 Amendment 2; NFR-SEC-03).

use serat_extract::contract::{
    BadMeta, DocumentMeta, Done, MAX_AUTHOR_BYTES, MAX_TITLE_BYTES, Message, is_date,
};

#[test]
fn a_done_from_before_the_field_still_parses() {
    let old = r#"{"type":"done","blocks":0,"page_count":null,"needs_ocr":false,"truncated":false}"#;
    let Ok(Message::Done(done)) = serde_json::from_str(old) else {
        panic!("not Done");
    };
    assert_eq!(done.meta, None);
    // And with none, none is written.
    assert_eq!(
        serde_json::to_string(&Message::Done(done)).expect("a line"),
        old
    );
}

#[test]
fn each_ceiling_and_form_is_checked() {
    let check = |title: Option<String>, author: Option<String>, date: Option<&str>| {
        Done {
            blocks: 0,
            page_count: None,
            needs_ocr: false,
            truncated: false,
            meta: Some(DocumentMeta {
                title,
                author,
                created: None,
                modified: date.map(str::to_owned),
            }),
        }
        .check()
    };
    let text = |n| Some("x".repeat(n));
    assert_eq!(
        check(
            text(MAX_TITLE_BYTES),
            text(MAX_AUTHOR_BYTES),
            Some("2026-12-31T23:59:60-23:59")
        ),
        Ok(())
    );
    for (title, author, date, bad) in [
        (text(MAX_TITLE_BYTES + 1), None, None, BadMeta::TooLong),
        (None, text(MAX_AUTHOR_BYTES + 1), None, BadMeta::TooLong),
        (text(0), None, None, BadMeta::Empty),
        (Some("a\u{9b}b".to_owned()), None, None, BadMeta::Control),
        (None, Some("a\tb".to_owned()), None, BadMeta::Control),
        (None, None, Some("2026-01-02T03:04:05"), BadMeta::Date),
        (
            None,
            None,
            Some("2026-01-02T03:04:05.000+01:00"),
            BadMeta::TooLong,
        ),
    ] {
        assert_eq!(check(title, author, date), Err(bad), "{date:?}");
    }
    for date in ["2026-01-02", "2028-02-29", "2026-01-02T03:04:05Z"] {
        assert!(is_date(date), "{date}");
    }
    for date in [
        "2026-1-2",
        "2026-00-01",
        "2026-02-29",
        "2100-02-29",
        "2026-04-31",
        "2026-01-02t03:04:05z",
        "2026-01-02T24:00:00Z",
        "2026-01-02T03:04:05+24:00",
        "2026-01-02T03:04:05+0100",
        "２026-01-02",
    ] {
        assert!(!is_date(date), "{date}");
    }
}
