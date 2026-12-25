//! The supervisor and the cache against a real confined child (task #256): the
//! contract's rules, one test each. FR-BIN-07, FR-BIN-08, NFR-REL-03, NFR-SEC-03;
//! threat-model.md T-06.
#![cfg(target_os = "linux")]

mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serat_core::{AssetExtractor, AssetLocator, ExtractionOutcome, VaultError, VaultPath};
use serat_extract::Extractor;
use serat_extract::contract::Limits;
use support::{Rig, hash_of, texts};

const BYTES: &[u8] = b"Title\nfirst line\nsecond line\n";

fn short() -> Limits {
    Limits {
        wall_clock_ms: 400,
        ..Limits::default()
    }
}

fn failed(outcome: &ExtractionOutcome) -> &str {
    match outcome {
        ExtractionOutcome::Failed { error, .. } => error,
        other => panic!("not a cached failure: {other:?}"),
    }
}

fn deferred(outcome: &ExtractionOutcome) -> &str {
    match outcome {
        ExtractionOutcome::Deferred { error } => error,
        other => panic!("not deferred: {other:?}"),
    }
}

#[test]
fn blocks_come_back_with_their_locators() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let extractor = rig.extractor("ok");
    let claimed = extractor.claims("application/pdf").expect("claimed");
    assert_eq!((claimed.name, claimed.version), ("pdf", 1));
    let ExtractionOutcome::Extracted {
        page_count,
        truncated,
        blocks,
        ..
    } = extractor.extract(&path, hash)
    else {
        panic!("not extracted");
    };
    assert_eq!((page_count, truncated), (Some(3), false));
    let blocks: Vec<_> = blocks.map(|b| b.expect("readable")).collect();
    let locators: Vec<&str> = blocks.iter().map(|b| b.locator.as_str()).collect();
    assert_eq!(locators, ["p:1", "p:2", "p:3"]);
    assert_eq!(
        (blocks[0].kind, blocks[0].heading_level),
        ("heading", Some(1))
    );
    assert_eq!(
        (blocks[1].kind, blocks[1].text.as_str()),
        ("para", "first line")
    );
}

#[test]
fn an_input_of_several_pieces_and_an_empty_one_arrive_whole() {
    let rig = Rig::new();
    let extractor = rig.extractor("ok");
    let big = "a line of text\n".repeat(20_000);
    let (path, hash) = rig.write("big.csv", big.as_bytes());
    assert_eq!(texts(extractor.extract(&path, hash)).len(), 20_000);
    let (path, hash) = rig.write("empty.csv", b"");
    assert!(texts(extractor.extract(&path, hash)).is_empty());
}

#[test]
fn a_hit_needs_no_worker_and_a_change_of_bytes_or_version_misses() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.docx", BYTES);
    let first = texts(rig.extractor("ok").extract(&path, hash));
    // A worker that would crash is never run.
    let broken = rig.extractor("crash");
    assert_eq!(texts(broken.extract(&path, hash)), first);
    let mime = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    assert!(broken.is_current(mime, hash));
    assert!(!broken.is_current(mime, hash_of(b"other")));
    assert!(!broken.is_current("image/png", hash));

    let (_, other) = rig.write("a.docx", b"new bytes\n");
    assert_eq!(failed(&broken.extract(&path, other)), "crashed");

    // An entry of an older version is not looked at: move this one to version 0.
    let v1 = rig.serat().join("extract/v1/docx-1");
    std::fs::rename(&v1, rig.serat().join("extract/v1/docx-0")).expect("rename");
    assert!(!broken.is_current(mime, hash));
    broken
        .clean_up(&|_| true)
        .expect("superseded versions are removed");
    assert!(!rig.serat().join("extract/v1/docx-0").exists());
}

#[test]
fn a_damaged_or_foreign_entry_is_a_miss() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let extractor = rig.extractor("ok");
    let first = texts(extractor.extract(&path, hash));
    let entry = rig.cache_files().pop().expect("an entry");
    let good = std::fs::read(&entry).expect("read");
    let text = String::from_utf8(good.clone()).expect("utf-8");
    for damage in [
        good[..good.len() - 5].to_vec(),
        text.replace("\"page\":2", "\"page\":0").into_bytes(),
        text.replace("\"blocks\":3", "\"blocks\":2").into_bytes(),
        [good.clone(), b"{}\n".to_vec()].concat(),
        text.replacen(&hash.to_hex(), &hash_of(b"x").to_hex(), 1)
            .into_bytes(),
    ] {
        std::fs::write(&entry, damage).expect("damage");
        assert_eq!(texts(extractor.extract(&path, hash)), first);
        assert_eq!(std::fs::read(&entry).expect("rewritten").len(), good.len());
    }
}

#[test]
fn a_refused_hello_gets_no_byte_of_the_file_and_leaves_no_entry() {
    for mode in ["link-only", "wrong-protocol", "wrong-extractor"] {
        let rig = Rig::new();
        let (path, hash) = rig.write("a.pdf", BYTES);
        let outcome = rig.extractor(mode).extract(&path, hash);
        match mode {
            "link-only" => assert!(matches!(outcome, ExtractionOutcome::Off), "{outcome:?}"),
            _ => assert_eq!(deferred(&outcome), "protocol_violation", "{mode}"),
        }
        let received = std::fs::read_to_string(rig.workers(mode).join("received"))
            .expect("the child saw its stdin close");
        assert_eq!(received, "0", "{mode}");
        assert_eq!(rig.cache_files(), Vec::<PathBuf>::new(), "{mode}");
    }
}

#[test]
fn a_failure_before_an_accepted_hello_is_not_cached() {
    for (mode, error) in [
        ("silent", "timed_out"),
        ("crash-early", "crashed"),
        ("sigsys-early", "sandbox_violation"),
        ("early-block", "protocol_violation"),
    ] {
        let rig = Rig::new();
        let (path, hash) = rig.write("a.pdf", BYTES);
        let outcome = rig.with_limits(mode, short()).extract(&path, hash);
        assert_eq!(deferred(&outcome), error, "{mode}");
        assert_eq!(rig.cache_files(), Vec::<PathBuf>::new(), "{mode}");
    }
}

#[test]
fn an_unconfinable_platform_turns_extraction_off_for_the_session() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let extractor = rig.extractor("unconfinable");
    assert!(matches!(
        extractor.extract(&path, hash),
        ExtractionOutcome::Off
    ));
    // No second worker: this one would crash.
    std::fs::remove_dir_all(rig.workers("unconfinable")).expect("remove");
    let _ = rig.workers("unconfinable");
    let (path, hash) = rig.write("b.pdf", b"b\n");
    assert!(matches!(
        extractor.extract(&path, hash),
        ExtractionOutcome::Off
    ));
    assert_eq!(rig.cache_files(), Vec::<PathBuf>::new());
}

#[test]
fn a_failure_after_hello_is_cached_under_its_kind_and_keeps_no_block() {
    for (mode, error) in [
        ("malformed", "malformed"),
        ("fail-late", "malformed"),
        ("sigsys", "sandbox_violation"),
        ("crash", "crashed"),
        ("hang", "timed_out"),
        ("half", "timed_out"),
        ("claims-verdict", "protocol_violation"),
        ("bad-block", "protocol_violation"),
        ("wrong-count", "protocol_violation"),
        ("no-terminal", "protocol_violation"),
        ("garbage", "protocol_violation"),
        ("long-line", "protocol_violation"),
    ] {
        let rig = Rig::new();
        let (path, hash) = rig.write("a.pdf", BYTES);
        let outcome = rig.with_limits(mode, short()).extract(&path, hash);
        assert_eq!(failed(&outcome), error, "{mode}");
        let files = rig.cache_files();
        assert_eq!(files.len(), 1, "{mode}: {files:?}");
        let entry = std::fs::read_to_string(&files[0]).expect("entry");
        assert_eq!(entry.lines().count(), 2, "{mode}: {entry}");
        // Answered from the cache, except a first timeout, which is owed a retry.
        let cached = rig.with_limits("ok", short());
        assert_eq!(
            cached.is_current("application/pdf", hash),
            error != "timed_out",
            "{mode}"
        );
    }
}

#[test]
fn an_empty_files_malformed_is_cached() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", b"");
    assert_eq!(
        failed(&rig.extractor("malformed").extract(&path, hash)),
        "malformed"
    );
    assert_eq!(rig.cache_files().len(), 1);
}

#[test]
fn a_timeout_has_one_retry() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let hangs = rig.with_limits("hang", short());
    assert_eq!(failed(&hangs.extract(&path, hash)), "timed_out");
    assert!(!hangs.is_current("application/pdf", hash));
    assert_eq!(failed(&hangs.extract(&path, hash)), "timed_out");
    assert!(hangs.is_current("application/pdf", hash));
    let started = Instant::now();
    assert_eq!(failed(&hangs.extract(&path, hash)), "timed_out");
    assert!(started.elapsed() < Duration::from_millis(300), "from cache");
}

#[test]
fn too_large_is_cached_without_a_worker_being_run_and_misses_under_a_raised_limit() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let limits = Limits {
        max_input_bytes: 4,
        ..Limits::default()
    };
    // Spawned, this one would give `crashed`.
    let small = rig.with_limits("crash-early", limits);
    assert_eq!(failed(&small.extract(&path, hash)), "too_large");
    assert!(small.is_current("application/pdf", hash));
    let raised = rig.extractor("ok");
    assert!(!raised.is_current("application/pdf", hash));
    assert_eq!(texts(raised.extract(&path, hash)).len(), 3);
}

#[test]
fn a_truncated_result_is_extracted_again_only_under_other_limits() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let _ = texts(rig.extractor("truncated").extract(&path, hash));
    assert!(rig.extractor("ok").is_current("application/pdf", hash));
    let other = Limits {
        max_blocks: 10,
        ..Limits::default()
    };
    assert!(
        !rig.with_limits("ok", other)
            .is_current("application/pdf", hash)
    );
}

#[test]
fn a_limit_the_worker_ignores_ends_it() {
    let base = Limits::default();
    for limits in [
        Limits {
            max_blocks: 2,
            ..base
        },
        Limits {
            max_text_bytes: 8,
            ..base
        },
        Limits {
            max_stream_bytes: 200,
            ..base
        },
    ] {
        let rig = Rig::new();
        let (path, hash) = rig.write("a.pdf", BYTES);
        let outcome = rig.with_limits("ok", limits).extract(&path, hash);
        assert_eq!(failed(&outcome), "protocol_violation", "{limits:?}");
    }
}

#[test]
fn a_worker_past_the_memory_cap_is_stopped() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", &vec![b'x'; 16 * 1024 * 1024]);
    let limits = Limits {
        memory_bytes: 12 * 1024 * 1024,
        ..Limits::default()
    };
    let outcome = rig.with_limits("ok", limits).extract(&path, hash);
    assert_eq!(failed(&outcome), "crashed");
}

#[test]
fn bytes_that_are_not_the_hashed_ones_give_nothing_and_no_entry() {
    let rig = Rig::new();
    let (path, _) = rig.write("a.pdf", BYTES);
    let outcome = rig.extractor("ok").extract(&path, hash_of(b"as indexed"));
    assert_eq!(deferred(&outcome), "content_changed");

    // Truncated after the supervisor took its size and before it was sent.
    let (path, hash) = rig.write("b.pdf", BYTES);
    let extractor = rig.extractor("slow-hello");
    let file = rig.vault().join("b.pdf");
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            std::fs::write(file, b"Ti").expect("truncate");
        });
        extractor.extract(&path, hash)
    });
    assert_eq!(deferred(&outcome), "content_changed");
    assert_eq!(rig.cache_files(), Vec::<PathBuf>::new());
}

#[test]
fn what_cannot_be_opened_is_io_and_not_cached() {
    let rig = Rig::new();
    let extractor = rig.extractor("ok");
    let gone = VaultPath::new("gone.pdf").expect("path");
    assert_eq!(deferred(&extractor.extract(&gone, hash_of(b""))), "io");
    std::fs::create_dir(rig.vault().join("dir.pdf")).expect("dir");
    let dir = VaultPath::new("dir.pdf").expect("path");
    assert_eq!(deferred(&extractor.extract(&dir, hash_of(b""))), "io");
    assert_eq!(rig.cache_files(), Vec::<PathBuf>::new());
}

#[test]
fn a_missing_worker_and_an_unclaimed_type_are_unavailable() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let extractor = rig.extractor("ok");
    std::fs::remove_file(rig.workers("ok").join("serat-extract-pdf")).expect("uninstall");
    assert!(extractor.claims("application/pdf").is_none());
    assert!(matches!(
        extractor.extract(&path, hash),
        ExtractionOutcome::Unavailable
    ));
    let (path, hash) = rig.write("a.png", BYTES);
    assert!(extractor.claims("image/png").is_none());
    assert!(matches!(
        extractor.extract(&path, hash),
        ExtractionOutcome::Unavailable
    ));
    let relative = Extractor::new(
        "workers".into(),
        rig.serat(),
        Arc::new(support::Root(rig.vault())),
        Limits::default(),
    );
    assert!(relative.is_err(), "never looked for on PATH");
}

#[test]
fn shutdown_ends_a_running_worker_at_once() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let extractor = rig.extractor("hang");
    let started = Instant::now();
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            extractor.shutdown();
        });
        extractor.extract(&path, hash)
    });
    deferred(&outcome);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(rig.cache_files(), Vec::<PathBuf>::new());
}

/// A read of the vault's file that hangs, as on a lost network drive.
struct Hangs;

impl AssetLocator for Hangs {
    fn locate(&self, _: &VaultPath) -> Result<PathBuf, VaultError> {
        loop {
            std::thread::park();
        }
    }
}

#[test]
fn a_hung_read_of_the_vault_does_not_hold_the_supervisor() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let extractor =
        Extractor::new(rig.workers("ok"), rig.serat(), Arc::new(Hangs), short()).expect("new");
    assert_eq!(deferred(&extractor.extract(&path, hash)), "io");
}

#[test]
fn a_link_in_the_cache_path_is_not_followed() {
    for linked in [".serat", ".serat/extract", ".serat/extract/v1/pdf-1"] {
        let rig = Rig::new();
        let (path, hash) = rig.write("a.pdf", BYTES);
        let outside = rig.dir.path().join("outside");
        std::fs::create_dir(&outside).expect("outside");
        let link = rig.vault().join(linked);
        std::fs::create_dir_all(link.parent().expect("parent")).expect("parents");
        std::os::unix::fs::symlink(&outside, &link).expect("link");
        let outcome = rig.extractor("ok").extract(&path, hash);
        assert_eq!(deferred(&outcome), "io", "{linked}");
        assert_eq!(std::fs::read_dir(&outside).expect("read").count(), 0);
    }
}

const CRASH_DIR: &str = "SERAT_EXTRACT_CRASH_DIR";

/// Run by the next test in a process of its own, which is then killed mid-write.
#[test]
#[ignore = "a helper process, not a test"]
fn extract_until_killed() {
    let Some(dir) = std::env::var_os(CRASH_DIR).map(PathBuf::from) else {
        return;
    };
    let extractor = Extractor::new(
        dir.join("workers/half"),
        dir.join("vault/.serat"),
        Arc::new(support::Root(dir.join("vault"))),
        Limits::default(),
    )
    .expect("extractor");
    let path = VaultPath::new("a.pdf").expect("path");
    let _ = extractor.extract(&path, hash_of(BYTES));
}

/// The app dies while an entry is half written (T-06; the definition of done).
#[test]
fn a_crash_mid_write_leaves_no_partial_entry() {
    let rig = Rig::new();
    let (path, hash) = rig.write("a.pdf", BYTES);
    let _ = rig.workers("half");
    let mut app = std::process::Command::new(std::env::current_exe().expect("self"))
        .args(["--exact", "extract_until_killed", "--ignored"])
        .env(CRASH_DIR, rig.dir.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("spawn");
    // Until the entry is being written: the worker hangs after its first block.
    let deadline = Instant::now() + Duration::from_secs(20);
    while rig.cache_files().is_empty() {
        assert!(Instant::now() < deadline, "nothing was being written");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(100));
    app.kill().expect("kill");
    app.wait().expect("reap");

    let left = rig.cache_files();
    assert!(
        left.iter()
            .all(|file| file.extension().is_none_or(|e| e != "ndjson")),
        "{left:?}"
    );
    let extractor = rig.extractor("ok");
    assert!(!extractor.is_current("application/pdf", hash));
    assert_eq!(texts(extractor.extract(&path, hash)).len(), 3);
    extractor.clean_up(&|_| true).expect("clean up");
    assert_eq!(rig.cache_files().len(), 1, "the temporary file is gone");
}
