//! Starting the test program as section 1 of the amendment starts a worker, and reading
//! what it answered.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

pub const SPIKE: &str = env!("CARGO_BIN_EXE_serat-extract-spike");
pub const SANDBOX: &str = "/usr/bin/sandbox-exec";
pub const DRAFT: &str = include_str!("worker.sb");
pub const LONG: Duration = Duration::from_secs(90);

/// `program args..`, confined by `profile` if there is one, with an empty environment.
/// `WORKER` is the program's canonical path, as the rules compare real paths.
pub fn command(profile: Option<&str>, program: &Path, args: &[&str]) -> Command {
    let program = fs::canonicalize(program).unwrap_or_else(|_| program.to_owned());
    let mut command = match profile {
        None => Command::new(&program),
        Some(profile) => {
            let mut command = Command::new(SANDBOX);
            let mut worker = std::ffi::OsString::from("WORKER=");
            worker.push(&program);
            command
                .arg("-D")
                .arg(worker)
                .arg("-p")
                .arg(profile)
                .arg(&program);
            command
        }
    };
    command.args(args).env_clear();
    command
}

#[derive(Debug)]
pub struct Out {
    pub pid: u32,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    /// The whole of it on one line, for a failure that says nothing else.
    pub fn line(&self) -> String {
        format!(
            "exit {:?} signal {:?} stdout {:?} stderr {:?}",
            self.code,
            self.signal,
            self.stdout.trim(),
            self.stderr.trim()
        )
    }
}

/// The process groups started and not yet seen to end, for the watchdog to kill.
static RUNNING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn running(pid: u32) {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
}

fn ended(pid: u32) {
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    running.retain(|&p| p != pid);
}

/// One probe with an end of its own: past `limit` it fails under its name, what it
/// started is killed, and the run goes on with the next.
pub fn bounded(name: &str, limit: Duration, probe: impl FnOnce() + Send + 'static) {
    println!("RESULT: {name} begins, with {} s", limit.as_secs());
    let (done, wait) = mpsc::channel();
    let thread = thread::spawn(move || {
        probe();
        let _ = done.send(());
    });
    match wait.recv_timeout(limit) {
        Ok(()) => println!("RESULT: {name} ended"),
        // It panicked: the test fails with what it said.
        Err(RecvTimeoutError::Disconnected) => {
            if let Err(panic) = thread.join() {
                std::panic::resume_unwind(panic);
            }
        }
        Err(RecvTimeoutError::Timeout) => {
            let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for pid in running {
                kill("KILL", &format!("-{pid}"));
            }
            println!(
                "RESULT: {name}: FAIL, not ended after {} s",
                limit.as_secs()
            );
            panic!("{name} did not end within {} s", limit.as_secs());
        }
    }
}

/// `target` is a process id, or `-id` for a process group.
pub fn kill(signal: &str, target: &str) {
    drop(
        Command::new("/bin/kill")
            .args(["-s", signal, "--", target])
            .status(),
    );
}

/// Runs to the end, or kills after `limit`, which shows as signal 9.
pub fn run(mut command: Command, stdin: &[u8], limit: Duration) -> Out {
    // A group of its own, so that the time limit ends what it started as well, which
    // would otherwise hold the pipes open.
    let mut child = command
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start");
    let pid = child.id();
    running(pid);
    let mut to = child.stdin.take().expect("stdin");
    let stdin = stdin.to_vec();
    thread::spawn(move || drop(to.write_all(&stdin)));
    let (done, wait) = mpsc::channel();
    thread::spawn(move || drop(done.send(child.wait_with_output())));
    let output = wait.recv_timeout(limit).or_else(|_| {
        kill("KILL", &format!("-{pid}"));
        wait.recv_timeout(Duration::from_secs(10))
    });
    ended(pid);
    let Ok(Ok(output)) = output else {
        return Out {
            pid,
            code: None,
            signal: None,
            stdout: String::new(),
            stderr: "not ended after it was killed".to_owned(),
        };
    };
    Out {
        pid,
        code: output.status.code(),
        signal: output.status.signal(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// A process that has said `ready` and waits; dropped, it is killed.
pub struct Waiting(pub Child);

impl Waiting {
    /// `Err` if it ended, or said nothing within a minute.
    pub fn start(mut command: Command, stdin: &[u8]) -> Result<Self, String> {
        let mut child = command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        running(child.id());
        if let Some(to) = child.stdin.as_mut() {
            to.write_all(stdin).map_err(|e| e.to_string())?;
        }
        let out = child.stdout.take().expect("stdout");
        let (said, hear) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            drop(BufReader::new(out).read_line(&mut line));
            drop(said.send(line));
        });
        let line = hear
            .recv_timeout(Duration::from_secs(60))
            .unwrap_or_default();
        let mut waiting = Self(child);
        if line.trim() == "ready" {
            return Ok(waiting);
        }
        kill("KILL", &format!("-{}", waiting.0.id()));
        let status = waiting.0.wait();
        let mut error = String::new();
        if let Some(e) = waiting.0.stderr.as_mut() {
            drop(e.read_to_string(&mut error));
        }
        Err(format!("said {line:?}, ended {status:?}, stderr {error:?}"))
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }

    /// Sends `signal` until the process is gone, a few times, then `KILL`. One `SEGV`
    /// from outside is not enough: Rust's stack-overflow handler takes the first, finds
    /// no overflow, puts the default back and returns.
    pub fn end_by(&mut self, signal: &str) -> Option<i32> {
        for attempt in 0..20 {
            kill(
                if attempt < 5 { signal } else { "KILL" },
                &self.0.id().to_string(),
            );
            thread::sleep(Duration::from_millis(500));
            if let Ok(Some(status)) = self.0.try_wait() {
                return status.signal();
            }
        }
        println!("RESULT: process {} did not end", self.0.id());
        None
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        drop(self.0.kill());
        for _ in 0..100 {
            if !self.alive() {
                ended(self.0.id());
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        println!("RESULT: process {} survived SIGKILL for 10 s", self.0.id());
    }
}

/// Eight random bytes as hexadecimal, for names nothing else has.
pub fn unique() -> String {
    random(8).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random(len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("random bytes");
    bytes
}

pub fn spike() -> PathBuf {
    PathBuf::from(SPIKE)
}

// ---- the profile the probes run under ----

/// Rules to add to the draft, in turn, until the test program starts. `false` marks one
/// that section 1 forbids: it is tried so that one run says what is needed, and it makes
/// probe 0 red.
const ADDITIONS: [(&str, bool); 7] = [
    (
        r#"(allow file-read* (literal "/dev/urandom") (literal "/dev/null"))"#,
        true,
    ),
    (
        r#"(allow sysctl-read (sysctl-name "kern.osrelease" "kern.ostype" "kern.osversion" "kern.osproductversion" "kern.bootargs" "kern.usrstack64" "kern.ngroups" "kern.argmax"))"#,
        true,
    ),
    (r#"(allow file-read-metadata (literal "/"))"#, false),
    (r#"(allow file-read* (literal "/"))"#, false),
    ("(allow sysctl-read)", false),
    ("(allow mach-lookup)", false),
    ("(allow default)", false),
];

pub struct Profile {
    pub text: String,
    pub added: Vec<(&'static str, bool)>,
    pub starts: bool,
}

pub fn starts(profile: &str) -> Result<(), String> {
    let out = run(
        command(Some(profile), &spike(), &["mac", "hello"]),
        b"",
        LONG,
    );
    if out.stdout.trim() == "answer ok" {
        Ok(())
    } else {
        Err(out.line())
    }
}

fn with(added: &[(&str, bool)]) -> String {
    added.iter().fold(DRAFT.to_owned(), |text, (rule, _)| {
        format!("{text}{rule}\n")
    })
}

/// The draft, or the draft with as few additions as start the program.
pub fn profile() -> &'static Profile {
    static FOUND: OnceLock<Profile> = OnceLock::new();
    FOUND.get_or_init(|| {
        let mut added: Vec<(&str, bool)> = Vec::new();
        let mut rest = ADDITIONS.iter();
        loop {
            match starts(&with(&added)) {
                Ok(()) => break,
                Err(why) => println!(
                    "RESULT: probe0 does not start with {} additions: {why}",
                    added.len()
                ),
            }
            let Some(next) = rest.next() else {
                return Profile {
                    text: with(&[]),
                    added,
                    starts: false,
                };
            };
            added.push(*next);
        }
        // Leave out each one that it starts without.
        for i in (0..added.len()).rev() {
            let mut fewer = added.clone();
            fewer.remove(i);
            if starts(&with(&fewer)).is_ok() {
                added = fewer;
            }
        }
        Profile {
            text: with(&added),
            added,
            starts: true,
        }
    })
}

pub fn confined() -> &'static str {
    &profile().text
}
