//! Starting the test program as section 1 of the amendment starts a worker, and reading
//! what it answered.

use std::cell::RefCell;
use std::fs;
use std::io::{BufRead, BufReader, PipeWriter, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

pub const SPIKE: &str = env!("CARGO_BIN_EXE_serat-extract-spike");
pub const SANDBOX: &str = "/usr/bin/sandbox-exec";
pub const DRAFT: &str = include_str!("worker.sb");
pub const LONG: Duration = Duration::from_secs(90);

/// Section 1's closing step, a constant: it closes every descriptor but 0, 1 and 2 and
/// then becomes what follows it, with no environment.
pub const CLOSING_STEP: &str = r#"for d in /dev/fd/*; do n=${d##*/}; case $n in [012]) ;; *[!0-9]*|'') exit 71 ;; *) eval "exec $n>&-" ;; esac; done; exec -c "$@""#;

/// The step with a plain `exec`, the control that shows what `-c` takes away: bash makes
/// variables of its own.
pub fn plain_step() -> String {
    CLOSING_STEP.replace("exec -c ", "exec ")
}

/// A command that runs `program` after `step`, which is [`CLOSING_STEP`] or the control's,
/// started in `/` as the supervisor starts it: a program is handed its folder whatever its
/// environment says.
pub fn after(step: &str, program: &str) -> Command {
    let mut command = Command::new("/bin/bash");
    command.args(["--noprofile", "--norc", "-p", "-c", step, "serat", program]);
    command.current_dir("/");
    command
}

/// `program args..`, with an empty environment. With a `profile`, confined by it as
/// section 1 starts a worker: the closing step, then `sandbox-exec`. `WORKER` is the
/// program's canonical path, as the rules compare real paths.
pub fn command(profile: Option<&str>, program: &Path, args: &[&str]) -> Command {
    built(profile, Some(CLOSING_STEP), program, args)
}

/// The same with a closing step of the caller's own, for the control of probe 9.
pub fn command_after(step: &str, profile: &str, program: &Path, args: &[&str]) -> Command {
    built(Some(profile), Some(step), program, args)
}

/// The same without the closing step, for the controls of probe 9.
pub fn unclosed(profile: &str, program: &Path, args: &[&str]) -> Command {
    built(Some(profile), None, program, args)
}

fn built(profile: Option<&str>, step: Option<&str>, program: &Path, args: &[&str]) -> Command {
    let program = fs::canonicalize(program).unwrap_or_else(|_| program.to_owned());
    let mut command = match profile {
        None => Command::new(&program),
        Some(profile) => {
            let mut command = match step {
                Some(step) => after(step, SANDBOX),
                None => Command::new(SANDBOX),
            };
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

/// What one probe has started, and whether its time is up.
#[derive(Default)]
struct Probe {
    stopped: AtomicBool,
    /// The process groups started and not yet seen to end, for the watchdog to kill.
    running: Mutex<Vec<u32>>,
}

impl Probe {
    fn groups(&self) -> Vec<u32> {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

thread_local! {
    /// The probe of this thread, if `bounded` started it.
    static CURRENT: RefCell<Option<Arc<Probe>>> = const { RefCell::new(None) };
}

fn current() -> Option<Arc<Probe>> {
    CURRENT.with(|current| current.borrow().clone())
}

/// A probe past its limit starts nothing more: it panics in its own thread.
fn still_in_time() {
    let stopped = current().is_some_and(|p| p.stopped.load(Ordering::SeqCst));
    assert!(!stopped, "the probe is past its limit and starts nothing");
}

fn running(pid: u32) {
    if let Some(probe) = current() {
        let mut running = probe.running.lock().unwrap_or_else(|e| e.into_inner());
        running.push(pid);
    }
}

fn ended(pid: u32) {
    if let Some(probe) = current() {
        let mut running = probe.running.lock().unwrap_or_else(|e| e.into_inner());
        running.retain(|&p| p != pid);
    }
}

/// One probe with an end of its own: past `limit` it fails under its name, starts nothing
/// more, what it started is killed, and the run goes on with the next.
pub fn bounded(name: &str, limit: Duration, probe: impl FnOnce() + Send + 'static) {
    println!("RESULT: {name} begins, with {} s", limit.as_secs());
    let state = Arc::new(Probe::default());
    let (done, wait) = mpsc::channel();
    let inside = state.clone();
    let thread = thread::spawn(move || {
        CURRENT.with(|current| *current.borrow_mut() = Some(inside));
        probe();
        let _ = done.send(());
    });
    let kill_all = || {
        for pid in state.groups() {
            kill("KILL", &format!("-{pid}"));
        }
    };
    match wait.recv_timeout(limit) {
        Ok(()) => println!("RESULT: {name} ended"),
        // It panicked: the test fails with what it said.
        Err(RecvTimeoutError::Disconnected) => {
            if let Err(panic) = thread.join() {
                std::panic::resume_unwind(panic);
            }
        }
        Err(RecvTimeoutError::Timeout) => {
            state.stopped.store(true, Ordering::SeqCst);
            kill_all();
            // Time for the thread to come to its next start and stop there.
            for _ in 0..100 {
                if thread.is_finished() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
                kill_all();
            }
            println!(
                "RESULT: {name}: FAIL, not ended after {} s; its thread ended: {}",
                limit.as_secs(),
                thread.is_finished()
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

/// What a started program has as its stderr.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stderr {
    Read,
    /// A pipe nobody can read, as section 1 gives a worker.
    Broken,
}

impl Stderr {
    fn stdio(self) -> Stdio {
        match self {
            Self::Read => Stdio::piped(),
            Self::Broken => broken_pipe(),
        }
    }
}

/// The writing end of a pipe whose reading end is closed. Made once; a byte is written
/// to it before each start, which must fail with `EPIPE`, or it is made anew.
fn broken_pipe() -> Stdio {
    static PIPE: Mutex<Option<PipeWriter>> = Mutex::new(None);
    let mut pipe = PIPE.lock().unwrap_or_else(|e| e.into_inner());
    for _ in 0..100 {
        if let Some(writer) = pipe.as_mut() {
            let refused = writer
                .write(b"x")
                .is_err_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe);
            if refused {
                return writer.try_clone().expect("the pipe").into();
            }
        }
        let (reader, writer) = std::io::pipe().expect("a pipe");
        drop(reader);
        *pipe = Some(writer);
    }
    panic!("no pipe could be broken");
}

/// Runs to the end, or kills after `limit`, which shows as signal 9.
pub fn run(command: Command, stdin: &[u8], limit: Duration) -> Out {
    run_with(command, stdin, limit, Stderr::Read)
}

pub fn run_with(mut command: Command, stdin: &[u8], limit: Duration, stderr: Stderr) -> Out {
    still_in_time();
    // A group of its own, so that the time limit ends what it started as well, which
    // would otherwise hold the pipes open.
    let mut child = command
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr.stdio())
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
    let Ok(Ok(output)) = output else {
        // It stays in the list, so that the watchdog tries again.
        return Out {
            pid,
            code: None,
            signal: None,
            stdout: String::new(),
            stderr: "not ended after it was killed".to_owned(),
        };
    };
    ended(pid);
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
    pub fn start(command: Command, stdin: &[u8]) -> Result<Self, String> {
        Self::start_with(command, stdin, Stderr::Read)
    }

    pub fn start_with(mut command: Command, stdin: &[u8], stderr: Stderr) -> Result<Self, String> {
        still_in_time();
        let mut child = command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr.stdio())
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

/// The line of the draft for the top folder, and the forms section 1 has it tried in.
/// The first with which the program starts is taken.
const ROOT: &str = "(allow file-read-data (literal \"/\") (literal \"/dev/fd\"))";
const FORMS: [&str; 3] = [
    ROOT,
    "(allow file-read-data (literal \"/\") (literal \"/dev/fd\"))\n(allow file-read-metadata (literal \"/\"))",
    "(allow file-read* (literal \"/\"))\n(allow file-read-data (literal \"/dev/fd\"))",
];

pub struct Profile {
    pub text: String,
    /// 1 to 3, or `None` if the program starts with none of them.
    pub form: Option<usize>,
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

fn with(form: &str) -> String {
    assert!(DRAFT.contains(ROOT), "the draft has the first form");
    DRAFT.replace(ROOT, form)
}

pub fn profile() -> &'static Profile {
    static FOUND: OnceLock<Profile> = OnceLock::new();
    FOUND.get_or_init(|| {
        for (number, form) in (1..).zip(FORMS) {
            let text = with(form);
            // Three tries, so that one slow or failed start does not widen the line.
            for attempt in 1..=3 {
                match starts(&text) {
                    Ok(()) => {
                        return Profile {
                            text,
                            form: Some(number),
                        };
                    }
                    Err(why) => println!(
                        "RESULT: probe0 does not start with form {number}, try {attempt}: {why}"
                    ),
                }
            }
        }
        // The other probes then say that it does not start, each under its own name.
        Profile {
            text: DRAFT.to_owned(),
            form: None,
        }
    })
}

pub fn confined() -> &'static str {
    &profile().text
}
