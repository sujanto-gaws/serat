//! NFR-SEC-03 and NFR-REL-03 on Linux (task #244): each forbidden act kills the
//! child and the parent names it. The `-unconfined` control arms show that the same
//! act succeeds without the filter, so a pass is the filter's doing.
#![cfg(target_os = "linux")]

mod parent;

use std::fs::File;
use std::io::Write;
use std::path::Path;

use parent::{ExtractError, run};
use serat_extract_worker::contract::{FailureKind, Limits};

const CHILD: &str = env!("CARGO_BIN_EXE_serat-extract-spike");
const INPUT_BYTES: usize = 300_000;

fn child(mode: &str, limits: &Limits) -> Result<Vec<u8>, ExtractError> {
    let mut input = tempfile::tempfile().expect("temp file");
    input.write_all(&vec![7; INPUT_BYTES]).expect("write");
    let input: File = {
        use std::io::Seek;
        input.rewind().expect("rewind");
        input
    };
    let memory = limits.memory_bytes.to_string();
    run(Path::new(CHILD), &[mode, &memory], input, limits)
}

#[test]
fn a_confined_child_reads_its_input_and_answers() {
    let out = child("read", &Limits::default()).expect("runs");
    assert_eq!(out, format!("{INPUT_BYTES}\n").into_bytes());
}

#[test]
fn a_panic_unwinds_under_the_list() {
    child("panic", &Limits::default()).expect("caught");
}

#[test]
fn a_forbidden_system_call_kills_the_child() {
    for mode in ["open", "socket", "connect", "read-other-fd"] {
        let error = child(mode, &Limits::default()).expect_err(mode);
        assert!(
            matches!(error, ExtractError::SandboxViolation),
            "{mode}: {error:?}"
        );
        assert_eq!(error.failure_kind(), FailureKind::SandboxViolation);
        child(&format!("{mode}-unconfined"), &Limits::default())
            .unwrap_or_else(|e| panic!("control arm {mode}: {e}"));
    }
}

#[test]
fn an_allocation_past_the_memory_cap_is_refused() {
    let limits = Limits {
        memory_bytes: 64 * 1024 * 1024,
        ..Limits::default()
    };
    let error = child("allocate", &limits).expect_err("refused");
    assert!(
        matches!(error, ExtractError::Crashed { signal: Some(6) }),
        "{error:?}"
    );
    child("allocate-unconfined", &Limits::default()).expect_err("the parent's cap alone holds");
}

#[test]
fn a_child_past_the_wall_clock_is_killed() {
    let limits = Limits {
        wall_clock_ms: 200,
        ..Limits::default()
    };
    let error = child("hang", &limits).expect_err("killed");
    assert!(matches!(error, ExtractError::TimedOut), "{error:?}");
}

#[test]
fn output_past_the_stream_cap_is_refused() {
    let limits = Limits {
        max_stream_bytes: 1,
        ..Limits::default()
    };
    let error = child("read", &limits).expect_err("too long");
    assert!(matches!(error, ExtractError::StreamTooLong), "{error:?}");
}
