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

/// The probe's binary, built once.
fn built() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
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
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|message| message["target"]["name"] == "serat-extract-spike")
            .find_map(|message| message["executable"].as_str().map(PathBuf::from))
            .expect("the binary's path")
    })
}

/// A copy of the probe at a path with spaces and non-ASCII letters, in a temporary
/// folder no container has been granted anything on. The folder goes with it.
struct Probe {
    dir: tempfile::TempDir,
    exe: PathBuf,
}

fn probe() -> Probe {
    let dir = tempfile::Builder::new()
        .prefix("serat probe ünï 中 ")
        .tempdir()
        .expect("temp dir");
    let exe = dir.path().join("probe.exe");
    std::fs::copy(built(), &exe).expect("copy");
    Probe { dir, exe }
}

#[derive(Debug)]
struct Ran {
    code: u32,
    said: String,
}

fn confined(args: &[&str], memory: u64) -> Ran {
    let probe = probe();
    let spawner = Spawner::new().expect("spawner");
    let Started {
        mut worker,
        stdin,
        mut stdout,
    } = spawner
        .launch(&probe.exe, args, memory)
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
    let probe = probe();
    let mut command = Command::new(&probe.exe);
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

/// The control arm of `mode` on `target`: without the confinement it is allowed.
fn allowed(mode: &str, target: &str) {
    let memory = MEMORY.to_string();
    let control = unconfined(&[&format!("{mode}-unconfined"), &memory, target]);
    assert!(
        control.said.starts_with("allowed"),
        "the control arm proves nothing: {control:?}"
    );
}

/// What the confined probe says of `mode` on `target`, which it must have refused.
fn denied(mode: &str, target: &str) -> String {
    let ran = confined(&[mode, &MEMORY.to_string(), target], MEMORY);
    assert_eq!(
        ran.code, 0,
        "the probe did not get as far as trying: {ran:?}"
    );
    assert!(
        ran.said.starts_with("denied"),
        "not refused: {mode} {target}: {ran:?}"
    );
    ran.said
}

/// Try `mode` on `target` both ways, one straight after the other: allowed without the
/// confinement, refused with it, with the Windows error `code`.
fn refused(mode: &str, target: &str, code: i32) {
    allowed(mode, target);
    let said = denied(mode, target);
    assert!(
        said.contains(&format!("(os Some({code}))")),
        "refused, but not with error {code}: {mode} {target}: {said}"
    );
}

/// Whether the control arm of a probe that leaves the machine can run here. CI says it
/// must (`SERAT_WINDOWS_STRICT`), so that a missing network is not a silent pass.
fn online(mode: &str, target: &str) -> bool {
    let memory = MEMORY.to_string();
    let control = unconfined(&[&format!("{mode}-unconfined"), &memory, target]);
    let online = control.said.starts_with("allowed");
    if !online {
        assert!(
            std::env::var_os("SERAT_WINDOWS_STRICT").is_none(),
            "no internet: {control:?}"
        );
        println!("SKIPPED: no internet for the control arm: {control:?}");
    }
    online
}

/// What a failure elsewhere in this file is read against. Asserts nothing.
#[test]
fn what_this_machine_is() {
    println!("elevated: {:?}", win_custody::is_elevated());
    println!("probe: {}", probe().exe.display());
    for (program, args) in [
        (
            "netsh",
            &["advfirewall", "show", "allprofiles", "state"][..],
        ),
        ("sc", &["query", "mpssvc"][..]),
        ("sc", &["query", "bfe"][..]),
        ("cmd", &["/d", "/c", "ver"][..]),
    ] {
        match Command::new(program).args(args).output() {
            Ok(out) => println!("{program}: {}", String::from_utf8_lossy(&out.stdout)),
            Err(e) => println!("{program}: {e}"),
        }
    }
}

/// A spawner whose services answer as `running` says.
fn with_services(running: IsRunning) -> Spawner {
    Spawner {
        running,
        ..Spawner::new().expect("spawner")
    }
}

/// The real query, on a machine where both run, and on a service that is not there.
#[test]
fn the_services_are_asked_of_windows() {
    for (name, _) in SERVICES {
        assert!(is_running(name).expect(name), "{name} is not running");
    }
    let missing = is_running("serat-no-such-service").expect_err("no such service");
    // ERROR_SERVICE_DOES_NOT_EXIST.
    assert_eq!(missing.raw_os_error(), Some(1060), "{missing}");
}

#[test]
fn both_services_running_lets_a_worker_start() {
    let probe = probe();
    let spawner = with_services(|_| Ok(true));
    let started = spawner.launch(&probe.exe, &["hang", &MEMORY.to_string()], MEMORY);
    assert!(started.is_ok(), "{:?}", started.err());
}

/// Each refuses with the sentence that names the service, and nothing after the check
/// runs: the container is not even opened, so no process is started.
#[test]
fn a_service_not_seen_running_refuses_the_worker() {
    let cases: [(&str, IsRunning, &str); 4] = [
        ("firewall stopped", |name| Ok(name != "mpssvc"), "(mpssvc)"),
        ("engine stopped", |name| Ok(name != "BFE"), "(BFE)"),
        (
            "missing",
            |_| Err(io::Error::from_raw_os_error(1060)),
            "(mpssvc)",
        ),
        (
            "query failed",
            |_| Err(io::ErrorKind::PermissionDenied.into()),
            "(mpssvc)",
        ),
    ];
    for (case, running, named) in cases {
        let probe = probe();
        let spawner = with_services(running);
        let limits = Limits::default();
        match spawner.start(&probe.exe, &limits) {
            Err(Refused::Unconfinable(detail)) => {
                assert!(detail.starts_with("The "), "{case}: {detail}");
                assert!(detail.contains(named), "{case}: {detail}");
                assert!(
                    detail.ends_with(
                        "is not running. Serat needs it to keep a document's reader off the \
                         network. Start it and open the vault again."
                    ),
                    "{case}: {detail}"
                );
            }
            Err(other) => panic!("{case}: {other:?}"),
            Ok(_) => panic!("{case}: a worker started"),
        }
        assert!(
            spawner.container.lock().expect("lock").is_none(),
            "{case}: the launch went on"
        );
    }
}

#[test]
fn the_probe_starts_confined_from_a_path_with_spaces_and_non_ascii() {
    let probe = probe();
    let spawner = Spawner::new().expect("spawner");
    let Started {
        mut stdin,
        mut stdout,
        worker: _worker,
    } = spawner
        .launch(&probe.exe, &["read", &MEMORY.to_string()], MEMORY)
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

/// Windows answers a container's loopback connection with a time-out and no error
/// code, which a connection with no block at all could also get. So what this relies on
/// is the listener: it hears the control arm, and nothing from the confined one.
#[test]
fn loopback_is_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let to = listener.local_addr().expect("address").to_string();
    let heard = || {
        // Long enough for a connection that was made to reach the queue.
        std::thread::sleep(Duration::from_millis(500));
        let mut heard = 0;
        while listener.accept().is_ok() {
            heard += 1;
        }
        heard
    };
    allowed("connect-tcp", &to);
    assert_eq!(heard(), 1, "the listener did not hear the control arm");
    denied("connect-tcp", &to);
    assert_eq!(heard(), 0, "the confined probe reached the listener");
    // Still listening.
    allowed("connect-tcp", &to);
    assert_eq!(heard(), 1);
}

/// The control arm needs the internet. Nothing is sent but the connection itself.
/// 10013 is `WSAEACCES`.
#[test]
fn an_outbound_connection_is_refused() {
    let to = "1.1.1.1:443";
    if online("connect-tcp", to) {
        refused("connect-tcp", to, 10013);
    }
}

/// A name lookup can carry data out through the system's resolver. 11001 is "no such
/// host", which a broken resolver also answers: the answer counts because the same name
/// resolves unconfined immediately before and immediately after.
#[test]
fn a_name_lookup_is_refused() {
    let name = "example.com:80";
    if online("resolve", name) {
        refused("resolve", name, 11001);
        allowed("resolve", name);
    }
}

#[test]
fn reading_a_file_outside_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("secret.md");
    std::fs::write(&file, "secret").expect("file");
    refused("read-file", file.to_str().expect("utf-8"), 5);
}

/// Creating `file` is refused. The control arm makes it first and it is removed, so the
/// confined arm tries to create it and not to overwrite somebody else's.
fn creating_is_refused(file: &Path) {
    let target = file.to_str().expect("utf-8");
    let _ = std::fs::remove_file(file);
    allowed("write-file", target);
    std::fs::remove_file(file).expect("the control arm made it");
    let said = denied("write-file", target);
    assert!(said.contains("(os Some(5))"), "{target}: {said}");
    assert!(!file.exists(), "{target}");
}

#[test]
fn writing_a_file_is_refused_outside_and_beside_the_binary() {
    let dir = tempfile::tempdir().expect("temp dir");
    creating_is_refused(&dir.path().join("new"));
    let beside = probe();
    creating_is_refused(&beside.dir.path().join("new"));
}

/// Every folder Windows made for the container, `AC\\Temp` and the Internet folders among
/// them, where a container may normally write.
#[test]
fn writing_the_containers_own_folder_is_refused() {
    // Starting any worker makes the container and closes its folder. This one only
    // unwinds a panic it catches: it says nothing and exits 0 when that works.
    let ran = confined(&["panic", &MEMORY.to_string()], MEMORY);
    assert_eq!((ran.code, ran.said.as_str()), (0, ""), "{ran:?}");
    let folder = package_folder().expect("folder");
    let folders: Vec<PathBuf> = tree(&folder)
        .expect("no link")
        .into_iter()
        .filter(|path| path.is_dir())
        .collect();
    println!("folders: {folders:?}");
    for name in ["Temp", "INetCache", "INetCookies", "INetHistory"] {
        assert!(folders.contains(&folder.join("AC").join(name)), "{name}");
    }
    let file = format!("serat-probe-{}", std::process::id());
    for inside in folders {
        creating_is_refused(&inside.join(&file));
    }
}

/// The rules are written once, and only where they are missing; a junction is refused.
#[test]
fn closing_a_folder_writes_once_and_refuses_a_junction() {
    let container = create_profile().expect("profile");
    let package = container.sid_string().expect("sid");
    let dir = tempfile::tempdir().expect("temp dir");
    let folder = dir.path().join("folder");
    std::fs::create_dir_all(folder.join("inner")).expect("folder");
    std::fs::write(folder.join("inner/file"), "x").expect("file");
    assert!(close_folder(&folder, &package).expect("closed"), "wrote");
    assert!(!close_folder(&folder, &package).expect("closed"), "again");

    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("elsewhere");
    let made = Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(folder.join("junction"))
        .arg(&elsewhere)
        .status()
        .expect("cmd");
    assert!(made.success());
    let refused = close_folder(&folder, &package).expect_err("a junction");
    assert!(refused.to_string().contains("junction"), "{refused}");
}

#[test]
fn only_a_shortage_is_worth_trying_again() {
    for code in [8, 14, 1450, 1453, 1455, 1816] {
        assert!(is_shortage(&io::Error::from_raw_os_error(code)), "{code}");
    }
    // Access denied, not an image, a virus, blocked by policy, the environment.
    for code in [5, 193, 225, 1260, 203] {
        assert!(!is_shortage(&io::Error::from_raw_os_error(code)), "{code}");
    }
}

/// Contract rule 5 and ADR-0024 Amendment 9 §2: these two and no other.
#[test]
fn the_worker_is_given_two_variables() {
    assert_eq!(ENVIRONMENT, ["SystemRoot", "LOCALAPPDATA"]);
    let ran = confined(&["env", &MEMORY.to_string()], MEMORY);
    let names: Vec<String> = ran.said.trim().split(',').map(str::to_uppercase).collect();
    for name in ENVIRONMENT {
        assert!(names.contains(&name.to_uppercase()), "{ran:?}");
    }
    for name in ["PATH", "USERPROFILE", "USERNAME", "APPDATA"] {
        assert!(!names.iter().any(|given| given == name), "{ran:?}");
    }
}

/// 1816 is `ERROR_NOT_ENOUGH_QUOTA`: the job's limit of one process.
#[test]
fn starting_a_process_is_refused() {
    let cmd = system_directory().expect("system").join("cmd.exe");
    refused("spawn", cmd.to_str().expect("utf-8"), 1816);
}

/// What one worker may do to another in the shared container (ADR-0024 Amendment 9 §4).
/// Records and asserts nothing about the answer. Reading another's memory is not tried:
/// win-custody opens no handle with that right.
#[test]
fn what_a_worker_may_do_to_another() {
    let other = probe();
    let spawner = Spawner::new().expect("spawner");
    let started = spawner
        .launch(&other.exe, &["hang", &MEMORY.to_string()], MEMORY)
        .unwrap_or_else(|(step, e)| {
            panic!(
                "no confined probe ({step}): {e} (os {:?})",
                e.raw_os_error()
            )
        });
    let pid = started.worker.process.pid().expect("pid").to_string();
    let ran = confined(&["open-process", &MEMORY.to_string(), &pid], MEMORY);
    println!("query, then terminate, of another worker: {ran:?}");
}

/// 0xc0000409 is how a Rust process ends when an allocation fails.
#[test]
fn allocating_past_the_cap_ends_the_process() {
    let cap: u64 = 128 * 1024 * 1024;
    let memory = cap.to_string();
    let small = format!("{}\n", cap / 8);
    let control = unconfined(&["allocate-after-small-unconfined", &memory]);
    assert_eq!(control.code, 0, "{control:?}");
    assert_eq!(control.said, format!("{small}{cap}\n"));
    let ran = confined(&["allocate-after-small", &memory], cap);
    assert_eq!(ran.code, 0xc000_0409, "{ran:?}");
    assert_eq!(ran.said, small, "{ran:?}");
}

/// One crash of `tests/crash-measure.ps1` (#258) or `tests/desktop-check.ps1` (#375): by
/// an abort, or by a stack overflow (`SERAT_CRASH_KIND=overflow`). The script makes
/// the marker (`SERAT_MARKER`), picks the arm (`SERAT_CRASH_ARM`) and searches the
/// reports afterwards. The marker reaches the probe as a document does, on stdin.
#[test]
#[ignore = "crashes on purpose; run by tests/desktop-check.ps1"]
fn an_abort_holding_a_marker() {
    let marker = std::env::var("SERAT_MARKER").expect("SERAT_MARKER");
    let arm = std::env::var("SERAT_CRASH_ARM").expect("SERAT_CRASH_ARM");
    let (mode, ends) = match std::env::var("SERAT_CRASH_KIND").as_deref() {
        Err(_) | Ok("abort") => ("abort-holding", 0xc000_0409),
        Ok("overflow") => ("overflow-holding", 0xc000_00fd),
        Ok(other) => panic!("SERAT_CRASH_KIND={other}"),
    };
    // How long the probe waits for the marker, for the script to look at it.
    let hold = std::env::var("SERAT_CRASH_HOLD_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(Duration::ZERO, Duration::from_millis);
    let memory = MEMORY.to_string();
    let probe = probe();
    let (code, said) = match arm.as_str() {
        // "confirm": unconfined too, but it calls `confine`, which refuses it.
        "unconfined" | "confirm" => {
            let mut child = Command::new(&probe.exe)
                .args([&format!("{mode}-{arm}"), &memory])
                .env_clear()
                .envs(
                    ENVIRONMENT
                        .iter()
                        .filter_map(|name| Some((name, std::env::var_os(name)?))),
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("the probe runs");
            let mut stdin = child.stdin.take().expect("stdin");
            std::thread::sleep(hold);
            stdin.write_all(marker.as_bytes()).expect("marker");
            drop(stdin);
            let out = child.wait_with_output().expect("the probe ends");
            (
                out.status.code().expect("a code").cast_unsigned(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        }
        "confined" => {
            let spawner = Spawner::new().expect("spawner");
            let Started {
                mut worker,
                mut stdin,
                mut stdout,
            } = spawner
                .launch(&probe.exe, &[mode, &memory], MEMORY)
                .unwrap_or_else(|(step, e)| panic!("no confined probe ({step}): {e}"));
            std::thread::sleep(hold);
            stdin.write_all(marker.as_bytes()).expect("marker");
            drop(stdin);
            let mut said = String::new();
            stdout.read_to_string(&mut said).expect("stdout");
            let start = Instant::now();
            let code = loop {
                if let Some(exit) = worker.try_exit().expect("exit code") {
                    break exit.code.expect("a code").cast_unsigned();
                }
                // A crash report being made holds the process open.
                assert!(start.elapsed() < Duration::from_secs(300), "still running");
                std::thread::sleep(Duration::from_millis(10));
            };
            (code, said)
        }
        other => panic!("SERAT_CRASH_ARM={other}"),
    };
    println!("{arm}: exit {code:#x}, said {said:?}");
    assert_eq!(said, format!("holding {}\n", marker.len()));
    assert_eq!(code, ends);
}

/// The clean-up of `tests/desktop-check.ps1`: both containers, the app's and the tests',
/// with their folders.
#[test]
#[ignore = "deletes the account's containers; run by tests/desktop-check.ps1"]
fn delete_the_containers() {
    for name in ["serat.extraction", "serat.extraction.test"] {
        AppContainerProfile::create_or_open(name, name, name)
            .and_then(AppContainerProfile::delete)
            .expect(name);
    }
}

/// The app's death closes the job's handle, and nothing else would end this child.
#[test]
fn closing_the_job_kills_the_worker() {
    let probe = probe();
    let spawner = Spawner::new().expect("spawner");
    let mut started = spawner
        .launch(&probe.exe, &["hang", &MEMORY.to_string()], MEMORY)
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
