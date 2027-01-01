//! The parts of the macOS probes that need no Mac (task #445; ADR-0024 Amendment 10
//! section 7): the crash-report search of probe 8, on made-up reports, so that it is known
//! to find something before a Mac is asked; and the lines probe 10 takes out.

#[path = "macos/lines.rs"]
mod lines;
#[path = "macos/report.rs"]
mod report;

use lines::without_each;
use report::{holders, prove, search, thread_state};

const MARKER: &[u8] = b"k3J9aQ7mZx2LpW8cVt5NrB1yHd6FsG4eUo0iMnKjQz7XhTqRa2PvCw9DbEl5Sg8Y";

fn ips(register: u64, note: &str) -> String {
    format!(
        "{{\"app_name\":\"sp8\"}}\n{{\"pid\":7,\"threads\":[{{\"threadState\":{{\"x\":[{{\"value\":{register}}}],\
         \"sp\":{{\"value\":6102}}}}}}],\"vmSummary\":\"{note}\"}}"
    )
}

#[test]
fn the_search_finds_what_is_planted() {
    prove(&ips(1, "nothing"), MARKER).expect("found");
}

#[test]
fn four_bytes_count_in_a_register_and_eight_elsewhere() {
    let four = u64::from(u32::from_le_bytes(*b"aQ7m"));
    let hits = search(&ips(four, ""), MARKER);
    assert!(hits.iter().any(|h| h.len == 4), "{hits:?}");
    assert_eq!(search(&ips(1, "aQ7mZx2"), MARKER), []);
    for note in [
        "aQ7mZx2L",
        "L2xZm7Qa",
        &format!("0x{:x}", u64::from_le_bytes(*b"aQ7mZx2L")),
        &format!("{}", u64::from_be_bytes(*b"aQ7mZx2L")),
        "613151376d5a78324c70",
        // Exactly 16 digits, with no prefix and with `0X`.
        &format!("{:016x}", u64::from_le_bytes(*b"aQ7mZx2L")),
        &format!("0X{:016X}", u64::from_le_bytes(*b"aQ7mZx2L")),
    ] {
        assert!(!search(&ips(1, note), MARKER).is_empty(), "{note}");
    }
    let three = u64::from_le_bytes(*b"aQ7\0\0\0\0\0");
    assert_eq!(search(&ips(three, ""), MARKER), []);
}

/// A report with two threads, the second the one that crashed, and the marker in a
/// register, in a vector register's text, in a field outside and in a field's name.
#[test]
fn the_field_names_are_listed_and_no_value() {
    let piece = u64::from_le_bytes(*b"aQ7mZx2L");
    let report = format!(
        "{{\"app_name\":\"sp8\"}}\n{{\"faultingThread\":1,\"threads\":[{{\"id\":5}},\
         {{\"triggered\":true,\"threadState\":{{\"x\":[{{\"value\":{piece}}},{{\"value\":2,\"symbol\":\"main\"}}],\
         \"flavor\":\"ARM\",\"v\":[\"aQ7mZx2L\"],\"sp\":{{\"value\":6102}}}}}}],\
         \"vmSummary\":\"L2xZm7Qa\",\"aQ7mZx2L\":1,\"images\":[{{\"base\":{piece}}}]}}"
    );
    let state = thread_state(&report).expect("the crashed thread");
    assert_eq!(
        state,
        [
            "flavor: text of 3 bytes",
            "sp: {value: a number}",
            "v: 1 items, with []",
            "x: 2 items, with [\"symbol\", \"value\"]",
        ]
    );
    let found = holders(&report, MARKER);
    let found: Vec<&str> = found.iter().map(String::as_str).collect();
    assert_eq!(
        found,
        [
            ".images[].base",
            ".threads[].threadState.v[]",
            ".vmSummary",
            ": the name of a field",
        ]
    );
    assert!(!format!("{state:?}{found:?}").contains("aQ7mZx2"));
}

#[test]
fn each_line_and_each_path_is_taken_out_once() {
    let profile = "; a (comment)\n(version 1)\n(deny default (with no-log))\n\
                   (allow file-read*\n  (literal \"/a\") ; (not this)\n  (subpath \"/b)\"))\n\
                   (allow signal (target self))\n";
    let units: Vec<_> = without_each(profile);
    let names: Vec<&str> = units.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names.len(), 4, "{names:?}");
    assert!(names[1].ends_with("(literal \"/a\")"), "{names:?}");
    assert!(!units[1].1.contains("\"/a\"") && units[1].1.contains("\"/b)\""));
    assert!(!units[2].1.contains("/b)") && units[2].1.contains("\"/a\""));
    assert!(!units[3].1.contains("signal") && units[3].1.contains("deny default"));
}
