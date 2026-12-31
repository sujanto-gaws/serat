//! The probe child (`serat-extract-spike`) under the confinement every worker gets,
//! and the same probe unconfined as the control arm: each thing it tries must work
//! without the confinement and be refused with it. Run with `--nocapture` to see what
//! Windows answered.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Instant;

use win_custody::{ProcessAccess, WaitOutcome};

use super::*;

const MEMORY: u64 = 256 * 1024 * 1024;

/// Build the probe once and copy it to a path with spaces and non-ASCII letters, in a
/// temporary folder no container has been granted anything on.
fn probe() -> &'static (PathBuf, PathBuf) {
    static PROBE: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    PROBE.get_or_init(|| {
        let out = Command::new(env!("CARGO"))
            .args([
                "build",
                "-p",
                "serat-extract-worker",
                "--bin",
                "serat-extract-spike",
                "--message-format=json",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("cargo runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let built = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|message| message["target"]["name"] == "serat-extract-spike")
            .find_map(|message| message["executable"].as_str().map(PathBuf::from))
            .expect("the binary's path");
        // Kept: the tests share it, and a static is never dropped.
        let dir = tempfile::Builder::new()
            .prefix("serat probe ünï 中 ")
            .tempdir()
            .expect("temp dir")
            .keep();
        let probe = dir.join("probe.exe");
        std::fs::copy(built, &probe).expect("copy");
        (dir, probe)
    })
}

#[derive(Debug)]
struct Ran {
    code: u32,
    said: String,
}

fn confined(args: &[&str], memory: u64) -> Ran {
    let spawner = Spawner::new().expect("spawner");
    let Started {
        mut worker,
        stdin,
        mut stdout,
    } = spawner
        .launch(&probe().1, args, memory)
        .unwrap_or_else(|(step, e)| {
            panic!(
                "no confined probe ({step}): {e} (os {:?})",
                e.raw_os_error()
            )
        });
    drop(stdin);
    let mut said = String::new();
    stdout.read_to_string(&mut said).expect("stdout");
    let start = Instant::now();
    let code = loop {
        if let Some(exit) = worker.try_exit().expect("exit code") {
            break exit.code.expect("a code").cast_unsigned();
        }
        assert!(start.elapsed() < Duration::from_secs(60), "still running");
        std::thread::sleep(Duration::from_millis(10));
    };
    println!("confined {args:?}: exit {code:#x}, said {said:?}");
    Ran { code, said }
}

/// The control arm: the same binary and environment, with no container and no job.
fn unconfined(args: &[&str]) -> Ran {
    let mut command = Command::new(&probe().1);
    command.args(args).env_clear().stdin(Stdio::null());
    for name in ENVIRONMENT {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let out = command.output().expect("the probe runs");
    let ran = Ran {
        code: out.status.code().expect("a code").cast_unsigned(),
        said: String::from_utf8_lossy(&out.stdout).into_owned(),
    };
    println!(
        "unconfined {args:?}: exit {:#x}, said {:?}",
        ran.code, ran.said
    );
    ran
}

/// Try `mode` on `target` both ways: allowed without the confinement, refused with it.
fn refused(mode: &str, target: &str) {
    let memory = MEMORY.to_string();
    let control = unconfined(&[&format!("{mode}-unconfined"), &memory, target]);
    assert!(
        control.said.starts_with("allowed"),
        "the control arm proves nothing: {control:?}"
    );
    let ran = confined(&[mode, &memory, target], MEMORY);
    assert_eq!(
        ran.code, 0,
        "the probe did not get as far as trying: {ran:?}"
    );
    assert!(
        ran.said.starts_with("denied"),
        "not refused: {mode} {target}: {ran:?}"
    );
}

/// What a failure elsewhere in this file is read against. Asserts nothing.
#[test]
fn what_this_machine_is() {
    println!("elevated: {:?}", win_custody::is_elevated());
    println!("probe: {}", probe().1.display());
    for (program, args) in [
        (
            "netsh",
            &["advfirewall", "show", "allprofiles", "state"][..],
        ),
        ("sc", &["query", "mpssvc"][..]),
        ("cmd", &["/d", "/c", "ver"][..]),
    ] {
        match Command::new(program).args(args).output() {
            Ok(out) => println!("{program}: {}", String::from_utf8_lossy(&out.stdout)),
            Err(e) => println!("{program}: {e}"),
        }
    }
}

#[test]
fn the_probe_starts_confined_from_a_path_with_spaces_and_non_ascii() {
    let spawner = Spawner::new().expect("spawner");
    let Started {
        mut stdin,
        mut stdout,
        worker: _worker,
    } = spawner
        .launch(&probe().1, &["read", &MEMORY.to_string()], MEMORY)
        .unwrap_or_else(|(step, e)| {
            panic!(
                "no confined probe ({step}): {e} (os {:?})",
                e.raw_os_error()
            )
        });
    stdin.write_all(b"12345").expect("stdin");
    drop(stdin);
    let mut said = String::new();
    stdout.read_to_string(&mut said).expect("stdout");
    // It confined itself, which on Windows is finding itself in a container.
    assert_eq!(said.trim(), "5", "{said:?}");
}

#[test]
fn loopback_is_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    refused(
        "connect-tcp",
        &listener.local_addr().expect("address").to_string(),
    );
}

/// The control arm needs the internet. Nothing is sent but the connection itself.
#[test]
fn an_outbound_connection_is_refused() {
    refused("connect-tcp", "1.1.1.1:443");
}

/// A name lookup can carry data out through the system's resolver.
#[test]
fn a_name_lookup_is_refused() {
    refused("resolve", "example.com:80");
}

#[test]
fn reading_a_file_outside_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("secret.md");
    std::fs::write(&file, "secret").expect("file");
    refused("read-file", file.to_str().expect("utf-8"));
}

#[test]
fn writing_a_file_is_refused_outside_and_beside_the_binary() {
    let dir = tempfile::tempdir().expect("temp dir");
    refused(
        "write-file",
        dir.path().join("new").to_str().expect("utf-8"),
    );
    refused("write-file", probe().0.join("new").to_str().expect("utf-8"));
}

#[test]
fn writing_the_containers_own_folder_is_refused() {
    // Makes the container and closes its folder.
    let _ = confined(&["panic", &MEMORY.to_string()], MEMORY);
    let folder = Path::new(&std::env::var_os("LOCALAPPDATA").expect("set"))
        .join("Packages")
        .join(PROFILE);
    let listed: Vec<_> = std::fs::read_dir(folder.join("AC"))
        .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    println!("{}: AC holds {listed:?}", folder.display());
    assert!(folder.join("AC").is_dir(), "no folder to try");
    refused(
        "write-file",
        folder.join("AC/serat-probe").to_str().expect("utf-8"),
    );
}

#[test]
fn starting_a_process_is_refused() {
    let cmd = system_directory().expect("system").join("cmd.exe");
    refused("spawn", cmd.to_str().expect("utf-8"));
}

#[test]
fn allocating_past_the_cap_ends_the_process() {
    let cap = 128 * 1024 * 1024;
    let memory = cap.to_string();
    let control = unconfined(&["allocate-unconfined", &memory]);
    assert_eq!(control.code, 0, "{control:?}");
    assert_eq!(control.said.trim(), memory);
    let ran = confined(&["allocate", &memory], cap);
    assert_ne!(ran.code, 0, "{ran:?}");
    assert_eq!(ran.said, "", "{ran:?}");
}

/// The app's death closes the job's handle, and nothing else would end this child.
#[test]
fn closing_the_job_kills_the_worker() {
    let spawner = Spawner::new().expect("spawner");
    let mut started = spawner
        .launch(&probe().1, &["hang", &MEMORY.to_string()], MEMORY)
        .unwrap_or_else(|(step, e)| {
            panic!(
                "no confined probe ({step}): {e} (os {:?})",
                e.raw_os_error()
            )
        });
    let process = &started.worker.process;
    let watch = Process::open(
        process.pid().expect("pid"),
        ProcessAccess::QueryLimitedAndSynchronize,
    )
    .expect("open");
    assert_eq!(
        watch.wait(Some(Duration::from_millis(500))).expect("wait"),
        WaitOutcome::TimedOut,
        "it ended by itself: {:?}",
        watch.exit_code()
    );
    drop(started.worker.job.take());
    assert_eq!(
        watch.wait(Some(Duration::from_secs(10))).expect("wait"),
        WaitOutcome::Signaled
    );
}
