//! A memory hard limit the app inherited (`ulimit -v`) is lower than the one asked
//! for: the child still runs, under the inherited one. Alone in its file because
//! lowering a hard limit cannot be undone in the process that does it.
//!
//! As root the kernel lets the limit be raised again, so only an unprivileged run
//! can fail here.
#![cfg(target_os = "linux")]

use std::fs::File;
use std::path::Path;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use serat_extract_worker::contract::Limits;
use serat_extract_worker::sandbox::run;

#[test]
fn a_lower_inherited_hard_limit_is_kept_not_raised() {
    let asked: u64 = 8 << 30;
    let hard = getrlimit(Resource::As)
        .maximum
        .map_or(4 << 30, |hard| hard.min(4 << 30));
    setrlimit(
        Resource::As,
        Rlimit {
            current: Some(hard),
            maximum: Some(hard),
        },
    )
    .expect("lowering is always allowed");

    let limits = Limits {
        memory_bytes: asked,
        ..Limits::default()
    };
    let input = File::open("/dev/null").expect("/dev/null");
    let child = Path::new(env!("CARGO_BIN_EXE_serat-extract-spike"));
    let out = run(child, &["read", &asked.to_string()], input, &limits).expect("runs");
    assert_eq!(out, b"0\n");
}
