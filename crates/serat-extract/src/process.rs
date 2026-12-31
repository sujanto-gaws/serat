//! The worker as a `std` child: Linux, where the worker confines itself and the parent
//! puts the memory limit on it, and the platforms with no confinement, where
//! [`SUPPORTED`] keeps anything from being run.

use std::io;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::thread;

use super::{Exit, Refused};
use crate::contract::Limits;

pub(super) const SUPPORTED: bool = cfg!(target_os = "linux");

/// Why, while not [`SUPPORTED`].
pub(super) const UNSUPPORTED: &str = "this platform has no confinement";

pub(super) type Input = ChildStdin;
pub(super) type Output = ChildStdout;

/// The thread every worker is spawned from. The workers ask to be killed when their
/// parent dies, and Linux means by that the spawning *thread* (`PR_SET_PDEATHSIG`), so
/// it must outlive every child: it ends only when its owner is dropped.
#[derive(Debug)]
pub(crate) struct Spawner {
    requests: Sender<(Command, SyncSender<io::Result<Child>>)>,
}

pub(super) struct Started {
    pub worker: Worker,
    pub stdin: Input,
    pub stdout: Output,
}

impl Spawner {
    pub(crate) fn new() -> io::Result<Self> {
        let (requests, queue) = mpsc::channel::<(Command, SyncSender<io::Result<Child>>)>();
        thread::Builder::new()
            .name("extract-spawn".to_owned())
            .spawn(move || {
                for (mut command, reply) in queue {
                    if let Err(unsent) = reply.send(command.spawn())
                        && let Ok(mut child) = unsent.0
                    {
                        stop(&mut child);
                    }
                }
            })?;
        Ok(Self { requests })
    }

    fn spawn(&self, command: Command) -> io::Result<Child> {
        let (reply, child) = mpsc::sync_channel(1);
        let gone = || io::Error::other("the spawn thread has ended");
        self.requests.send((command, reply)).map_err(|_| gone())?;
        child.recv().map_err(|_| gone())?
    }

    /// Start `worker` with its memory limit on, before it has any input (contract
    /// rule 6).
    pub(super) fn start(&self, worker: &Path, limits: &Limits) -> Result<Started, Refused> {
        let mut command = Command::new(worker);
        command
            .env_clear()
            // Not inside the vault (contract rule 5).
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Drained to nowhere: it can quote the document and is never stored.
            .stderr(Stdio::null());
        let mut child = match self.spawn(command) {
            Ok(child) => Worker(child),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Refused::Missing),
            Err(_) => return Err(Refused::Io),
        };
        if !limit_memory(&child.0, limits.memory_bytes) {
            return Err(Refused::Unconfinable(
                "the memory limit could not be set".to_owned(),
            ));
        }
        lower_priority(&child.0);
        let (Some(stdin), Some(stdout)) = (child.0.stdin.take(), child.0.stdout.take()) else {
            return Err(Refused::Io);
        };
        Ok(Started {
            worker: child,
            stdin,
            stdout,
        })
    }
}

/// Kills and reaps the worker on every way out.
pub(super) struct Worker(Child);

impl Worker {
    pub(super) fn try_exit(&mut self) -> io::Result<Option<Exit>> {
        Ok(self.0.try_wait()?.map(|status| Exit {
            code: status.code(),
            by_sandbox: killed_by_sandbox(status),
        }))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        stop(&mut self.0);
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
fn killed_by_sandbox(status: std::process::ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    #[cfg(target_os = "linux")]
    let sigsys = Some(rustix::process::Signal::SYS.as_raw());
    #[cfg(not(target_os = "linux"))]
    let sigsys = None;
    status.signal().is_some() && status.signal() == sigsys
}

#[cfg(not(unix))]
fn killed_by_sandbox(_: std::process::ExitStatus) -> bool {
    false
}

/// Put the memory limit on the child.
#[cfg(target_os = "linux")]
fn limit_memory(child: &Child, bytes: u64) -> bool {
    use rustix::process::{Pid, Resource, Rlimit, getrlimit, prlimit};
    // A hard limit cannot be raised, and the child's is the one it inherited.
    let bytes = getrlimit(Resource::As)
        .maximum
        .map_or(bytes, |hard| hard.min(bytes));
    let limit = Rlimit {
        current: Some(bytes),
        maximum: Some(bytes),
    };
    let Some(pid) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) else {
        return false;
    };
    match prlimit(Some(pid), Resource::As, limit) {
        Ok(_) => true,
        // Already dead. It gets no input, and its status says how it ended.
        Err(e) => e == rustix::io::Errno::SRCH,
    }
}

/// No mechanism on this platform yet, so nothing is run (design goal 5).
#[cfg(not(target_os = "linux"))]
fn limit_memory(_: &Child, _: u64) -> bool {
    false
}

/// The niceness a worker runs at (ADR-0024 decision 4 item 2).
#[cfg(target_os = "linux")]
const WORKER_NICE: i32 = 10;

/// Before it has input. A worker that could not be lowered still runs: this is about
/// the keystroke's share of the CPU, not about containment.
#[cfg(target_os = "linux")]
fn lower_priority(child: &Child) {
    use rustix::process::{Pid, setpriority_process};
    if let Some(pid) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
        let _ = setpriority_process(Some(pid), WORKER_NICE);
    }
}

#[cfg(not(target_os = "linux"))]
fn lower_priority(_: &Child) {}
