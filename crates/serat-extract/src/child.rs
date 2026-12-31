//! One worker process from spawn to reap, and the verdict on it (ADR-0024; the
//! contract's rules 5, 6, 8 and 9; FR-BIN-07, NFR-REL-03, NFR-SEC-03).
//!
//! The thread that supervises never blocks on the vault's file or on the child: the
//! file is opened and read on a feeder thread, stdout is read on a reader thread, and
//! both are waited for in short slices against the clock and the shutdown flag. A
//! feeder stuck on a network drive is left behind rather than joined.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use serat_core::{AssetLocator, VaultPath};

use crate::cache::Pending;
use crate::contract::{
    Done, EXIT_DONE, EXIT_FAILED, Enforcement, ExtractorId, FailureKind, Limits, MAX_LINE_BYTES,
    Message, PROTOCOL_VERSION, Request,
};

/// How often a wait looks at the shutdown flag.
const SLICE: Duration = Duration::from_millis(20);

/// How long a worker whose `Hello` was refused has to end after its stdin closed.
const REFUSED_GRACE: Duration = Duration::from_millis(500);

/// Most bytes of a worker's `detail` kept.
const DETAIL_BYTES: usize = 512;

/// Spawning, limiting and killing: what differs between the platforms.
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "process.rs")]
mod platform;

pub(crate) use platform::Spawner;

/// Why no worker was started.
#[derive(Debug)]
enum Refused {
    /// The binary is not there.
    Missing,
    /// The confinement could not be applied, so nothing ran unconfined. Says what
    /// failed, with nothing of the vault in it.
    Unconfinable(String),
    Io,
}

/// How a worker's process ended.
#[derive(Debug, Clone, Copy)]
struct Exit {
    code: Option<i32>,
    /// Ended by the sandbox itself.
    by_sandbox: bool,
}

/// What to run, and on what.
pub(crate) struct Job<'a> {
    pub worker: PathBuf,
    pub id: ExtractorId,
    pub limits: Limits,
    pub hash: String,
    pub locator: Arc<dyn AssetLocator>,
    pub path: VaultPath,
    pub spawner: &'a Spawner,
    pub feeders: &'a Arc<AtomicUsize>,
    pub shutdown: &'a AtomicBool,
}

/// How it ended.
#[derive(Debug)]
pub(crate) enum Verdict {
    /// The stream is complete and every block of it is in the pending entry.
    Done(Done),
    /// It is not. `hello_accepted` decides, with the kind, whether this is cached.
    Failed {
        kind: FailureKind,
        hello_accepted: bool,
        detail: String,
    },
    /// The worker binary is not there.
    Missing,
    /// The pending entry could not be written.
    Cache,
    /// The owner is shutting down.
    Shutdown,
}

impl Verdict {
    fn failed(kind: FailureKind, hello_accepted: bool) -> Self {
        Self::Failed {
            kind,
            hello_accepted,
            detail: String::new(),
        }
    }
}

/// No worker may run here, and why.
fn unconfined(detail: String) -> Verdict {
    Verdict::Failed {
        kind: FailureKind::ConfinementUnavailable,
        hello_accepted: false,
        detail,
    }
}

/// Why a wait gave nothing.
enum Waited {
    TimedOut,
    Shutdown,
    Gone,
}

fn wait_for<T>(from: &Receiver<T>, deadline: Instant, shutdown: &AtomicBool) -> Result<T, Waited> {
    loop {
        if shutdown.load(Ordering::Relaxed) {
            return Err(Waited::Shutdown);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match from.recv_timeout(left.min(SLICE)) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Disconnected) => return Err(Waited::Gone),
            Err(RecvTimeoutError::Timeout) if left.is_zero() => return Err(Waited::TimedOut),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

impl Waited {
    fn verdict(self, hello_accepted: bool) -> Verdict {
        match self {
            Self::TimedOut => Verdict::failed(FailureKind::TimedOut, hello_accepted),
            Self::Shutdown => Verdict::Shutdown,
            Self::Gone => Verdict::failed(FailureKind::Io, hello_accepted),
        }
    }
}

/// The feeder's two answers: the size of what it opened, and whether its reads failed.
struct Feeder {
    opened: Receiver<io::Result<u64>>,
    send_to: SyncSender<platform::Input>,
    read_failed: Receiver<()>,
}

/// Most feeder threads one extractor has alive. A hung read cannot be interrupted, so
/// each one stays until the filesystem answers; the queue runs at most four at once.
const MAX_FEEDERS: usize = 16;

/// One live feeder thread, counted until it ends.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(live: &Arc<AtomicUsize>) -> Option<Self> {
        live.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n < MAX_FEEDERS).then_some(n + 1)
        })
        .ok()
        .map(|_| Self(Arc::clone(live)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Open the file on a thread of its own, then stream it once told where to.
fn feeder(
    locator: Arc<dyn AssetLocator>,
    path: VaultPath,
    live: &Arc<AtomicUsize>,
) -> io::Result<Feeder> {
    let slot = Slot::take(live).ok_or_else(|| io::Error::other("too many hung reads"))?;
    let (opened_tx, opened) = mpsc::sync_channel(1);
    let (send_to, stdin_rx) = mpsc::sync_channel::<platform::Input>(1);
    let (failed_tx, read_failed) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("extract-feed".to_owned())
        .spawn(move || {
            let _slot = slot;
            let file = open_regular(locator.as_ref(), &path);
            let (file, size) = match file {
                Ok(opened) => opened,
                Err(e) => return drop(opened_tx.send(Err(e))),
            };
            if opened_tx.send(Ok(size)).is_err() {
                return;
            }
            // Closed without a handle: the worker is not to have the file.
            let Ok(mut stdin) = stdin_rx.recv() else {
                return;
            };
            if copy_at_most(file, &mut stdin, size).is_err() {
                // Reported before stdin closes, so it is seen before the worker's
                // complaint about the short input.
                let _ = failed_tx.send(());
            }
        })?;
    Ok(Feeder {
        opened,
        send_to,
        read_failed,
    })
}

/// Read-only, and only a regular file (FR-BIN-19).
fn open_regular(locator: &dyn AssetLocator, path: &VaultPath) -> io::Result<(File, u64)> {
    let path = locator.locate(path).map_err(io::Error::other)?;
    // Checked before the open, which on a FIFO would wait for a writer. A file swapped
    // for one between the two still would: accepted, as in serat-vault's gate (#388).
    if !std::fs::metadata(&path)?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok((file, meta.len()))
}

/// Send at most `size` bytes, a piece at a time. A worker that stops reading is not an
/// error here: its exit status says why. A failure to read is.
fn copy_at_most(from: impl Read, to: &mut impl Write, size: u64) -> io::Result<()> {
    let mut from = from.take(size);
    let mut piece = vec![0; 64 * 1024];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                if to.write_all(&piece[..n]).is_err() {
                    return Ok(());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// What the reader thread sends.
enum Line {
    Whole(Vec<u8>),
    /// Past `MAX_LINE_BYTES` or `max_stream_bytes`.
    TooLong,
    /// The end, with any unterminated tail ignored: the exit status is asked first.
    End {
        partial: bool,
    },
}

fn reader(stdout: platform::Output, max_stream: u64) -> io::Result<Receiver<Line>> {
    // Bounded, so a flood costs a few lines of memory and not the whole stream.
    let (send, lines) = mpsc::sync_channel(4);
    thread::Builder::new()
        .name("extract-read".to_owned())
        .spawn(move || {
            let mut from = BufReader::new(stdout);
            let mut total = 0u64;
            loop {
                let mut line = Vec::new();
                let read = (&mut from)
                    .take(MAX_LINE_BYTES as u64 + 1)
                    .read_until(b'\n', &mut line);
                total += line.len() as u64;
                let item = match read {
                    _ if total > max_stream || line.len() > MAX_LINE_BYTES => Line::TooLong,
                    Ok(_) if line.last() == Some(&b'\n') => {
                        line.pop();
                        Line::Whole(line)
                    }
                    _ => Line::End {
                        partial: !line.is_empty(),
                    },
                };
                let last = !matches!(item, Line::Whole(_));
                if send.send(item).is_err() || last {
                    return;
                }
            }
        })?;
    Ok(lines)
}

/// A child can close stdout and keep running, so the clock covers the exit too.
fn wait_exit(
    child: &mut platform::Worker,
    deadline: Instant,
    shutdown: &AtomicBool,
) -> Result<Exit, Waited> {
    let mut pause = Duration::from_micros(50);
    loop {
        if let Some(exit) = child.try_exit().map_err(|_| Waited::Gone)? {
            return Ok(exit);
        }
        if shutdown.load(Ordering::Relaxed) {
            return Err(Waited::Shutdown);
        }
        if Instant::now() >= deadline {
            return Err(Waited::TimedOut);
        }
        thread::sleep(pause);
        pause = (pause * 2).min(SLICE);
    }
}

/// Run one worker over one file, writing the block messages into `entry` as they pass.
pub(crate) fn run(job: Job<'_>, entry: &mut Pending) -> Verdict {
    if !platform::SUPPORTED {
        return unconfined("this platform has no confinement".to_owned());
    }
    let io_failure = || Verdict::failed(FailureKind::Io, false);
    let wall_clock = Duration::from_millis(job.limits.wall_clock_ms);

    let Ok(feeder) = feeder(Arc::clone(&job.locator), job.path.clone(), job.feeders) else {
        return io_failure();
    };
    let size = match wait_for(&feeder.opened, Instant::now() + wall_clock, job.shutdown) {
        Ok(Ok(size)) => size,
        // The open hung or failed: the moment's fault, whichever it was.
        Err(Waited::Shutdown) => return Verdict::Shutdown,
        Ok(Err(_)) | Err(_) => return io_failure(),
    };
    if size > job.limits.max_input_bytes {
        return Verdict::failed(FailureKind::TooLarge, false);
    }

    // Spawn to exit.
    let deadline = Instant::now() + wall_clock;
    // Every way out of here kills and reaps it. Both pipes then break, which ends the
    // reader, and ends a feeder that is writing.
    let platform::Started {
        worker: mut child,
        mut stdin,
        stdout,
    } = match job.spawner.start(&job.worker, &job.limits) {
        Ok(started) => started,
        Err(Refused::Missing) => return Verdict::Missing,
        Err(Refused::Unconfinable(detail)) => return unconfined(detail),
        Err(Refused::Io) => return io_failure(),
    };
    let request = Request {
        protocol: PROTOCOL_VERSION,
        input_bytes: size,
        hash: job.hash.clone(),
        limits: job.limits,
    };
    let Ok(mut request) = serde_json::to_vec(&request) else {
        return io_failure();
    };
    request.push(b'\n');
    // Far smaller than a pipe's buffer, so this cannot block. A broken pipe is left
    // to the exit status.
    let _ = stdin.write_all(&request);
    let Ok(lines) = reader(stdout, job.limits.max_stream_bytes) else {
        return io_failure();
    };

    let mut stream = Stream {
        job: &job,
        stdin: Some(stdin),
        send_to: Some(feeder.send_to),
        accepted: false,
        blocks: 0,
        text_bytes: 0,
        terminal: None,
    };
    let partial = loop {
        match wait_for(&lines, deadline, job.shutdown) {
            Ok(Line::Whole(line)) => match stream.take(&line, entry) {
                Ok(()) => {}
                Err(refused) => {
                    // Closing stdin tells a refused worker it gets no file.
                    drop(stream.stdin.take());
                    drop(stream.send_to.take());
                    if !stream.accepted {
                        let _ = wait_exit(&mut child, Instant::now() + REFUSED_GRACE, job.shutdown);
                    }
                    return refused;
                }
            },
            Ok(Line::TooLong) => {
                return Verdict::failed(FailureKind::ProtocolViolation, stream.accepted);
            }
            Ok(Line::End { partial }) => break partial,
            Err(waited) => return waited.verdict(stream.accepted),
        }
    };
    let Stream {
        accepted,
        blocks,
        terminal,
        ..
    } = stream;
    let status = match wait_exit(&mut child, deadline, job.shutdown) {
        Ok(status) => status,
        Err(waited) => return waited.verdict(accepted),
    };
    // The supervisor's own read failed: whatever the worker made of the short input.
    if feeder.read_failed.try_recv().is_ok() {
        return Verdict::failed(FailureKind::Io, accepted);
    }
    if status.by_sandbox {
        return Verdict::failed(FailureKind::SandboxViolation, accepted);
    }
    let code = match status.code {
        Some(code @ (EXIT_DONE | EXIT_FAILED)) => code,
        _ => return Verdict::failed(FailureKind::Crashed, accepted),
    };
    match terminal {
        Some(Message::Done(done))
            if code == EXIT_DONE && !partial && accepted && done.blocks == blocks =>
        {
            Verdict::Done(done)
        }
        Some(Message::Failed { kind, mut detail })
            if code == EXIT_FAILED
                && !partial
                && kind.worker_may_report()
                // Before the file is sent, its size is the supervisor's to judge.
                && (accepted || kind != FailureKind::TooLarge)
                // Once it has said it is confined and has the file, a worker may
                // not switch extraction off for everyone else's.
                && !(accepted && kind == FailureKind::ConfinementUnavailable) =>
        {
            let mut end = detail.len().min(DETAIL_BYTES);
            while !detail.is_char_boundary(end) {
                end -= 1;
            }
            detail.truncate(end);
            Verdict::Failed {
                kind,
                hello_accepted: accepted,
                detail,
            }
        }
        _ => Verdict::failed(FailureKind::ProtocolViolation, accepted),
    }
}

/// The state of one worker's stdout.
struct Stream<'a, 'b> {
    job: &'a Job<'b>,
    stdin: Option<platform::Input>,
    send_to: Option<SyncSender<platform::Input>>,
    accepted: bool,
    blocks: u32,
    text_bytes: u64,
    terminal: Option<Message>,
}

impl Stream<'_, '_> {
    /// One line. `Err` is a verdict that ends the worker now.
    fn take(&mut self, line: &[u8], entry: &mut Pending) -> Result<(), Verdict> {
        let violation = Verdict::failed(FailureKind::ProtocolViolation, self.accepted);
        let Ok(message) = serde_json::from_slice::<Message>(line) else {
            return Err(violation);
        };
        if self.terminal.is_some() {
            return Err(violation);
        }
        match message {
            Message::Hello {
                protocol,
                extractor,
                confinement,
            } => {
                if self.accepted || protocol != PROTOCOL_VERSION || extractor != self.job.id {
                    return Err(violation);
                }
                if confinement.network != Enforcement::Os {
                    return Err(unconfined(
                        "the worker reports no operating-system confinement".to_owned(),
                    ));
                }
                // The one place the file is released to a worker.
                if let (Some(send_to), Some(stdin)) = (self.send_to.take(), self.stdin.take()) {
                    let _ = send_to.send(stdin);
                }
                self.accepted = true;
            }
            Message::Block(block) => {
                let limits = &self.job.limits;
                self.text_bytes = self.text_bytes.saturating_add(block.text_bytes());
                if !self.accepted
                    || block.check(self.job.id.format).is_err()
                    || self.blocks >= limits.max_blocks
                    || self.text_bytes > limits.max_text_bytes
                {
                    return Err(violation);
                }
                self.blocks += 1;
                // The worker's own bytes, so the entry is what it sent.
                if entry.line(line).is_err() {
                    return Err(Verdict::Cache);
                }
            }
            terminal @ (Message::Done(_) | Message::Failed { .. }) => {
                if let Message::Done(done) = &terminal
                    && done.check().is_err()
                {
                    return Err(violation);
                }
                self.terminal = Some(terminal);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Broken;

    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("the drive went away"))
        }
    }

    /// The source of the `Io` verdict: a failed read is told apart from a worker that
    /// stopped reading.
    #[test]
    fn a_failed_read_is_an_error_and_a_broken_pipe_is_not() {
        assert!(copy_at_most(Broken, &mut Vec::new(), 10).is_err());

        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        assert!(copy_at_most(&b"abc"[..], &mut Closed, 3).is_ok());

        let mut sent = Vec::new();
        copy_at_most(&b"grown past its size"[..], &mut sent, 5).expect("copies");
        assert_eq!(sent, b"grown");
    }
}
