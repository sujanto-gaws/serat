//! The macOS probes' side inside the test program (task #445; ADR-0024 Amendment 10
//! sections 1 and 7):
//! `serat-extract-spike mac [worker=yes|exec] [limits=all|cpu] [memory=N] [cpu=S] OP ..`.
//! It sets the limits it is asked for, tries one thing and says what answered, with the
//! error's number. `tests/macos_probes.rs` judges. Nothing here ships.
//!
//! `worker=yes` first does what section 1 has a worker do with what it was handed, and
//! the `exec` that must fail; `worker=exec` does the `exec` alone. From that `exec` on,
//! SIGPIPE ends the program, so nothing is written to stderr in either.

use std::fmt::Write as _;
use std::hint::black_box;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::os::fd::AsFd;
use std::os::unix::process::{CommandExt, ExitStatusExt, parent_id};
use std::process::{Command, ExitCode};
use std::time::Duration;

use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, Resource, Rlimit, Signal, getrlimit, kill_process, setrlimit};

/// The size of the marker that the crash probes hold.
const MARKER: usize = 64;

pub fn run() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(2).collect();
    let (mut limits, mut memory, mut cpu) = (String::new(), 512 << 20, 65);
    let mut worker = String::new();
    while let Some((key, value)) = args.first().and_then(|a| a.split_once('=')) {
        match key {
            "worker" => worker = value.to_owned(),
            "limits" => limits = value.to_owned(),
            "memory" => memory = value.parse().unwrap_or(memory),
            "cpu" => cpu = value.parse().unwrap_or(cpu),
            _ => break,
        }
        args.remove(0);
    }
    if let Err(why) = as_worker(&worker) {
        let _ = say(&format!("refused: {why}"));
        return ExitCode::from(4);
    }
    if let Err(e) = apply(&limits, memory, cpu, !worker.is_empty()) {
        let _ = say(&format!("refused: limits could not be set: {e}"));
        return ExitCode::from(3);
    }
    let op = if args.is_empty() {
        String::new()
    } else {
        args.remove(0)
    };
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let number = |i: usize| arg(i).parse::<u64>().unwrap_or(0);

    match op.as_str() {
        "hello" => answer(Ok(())),
        "tcp" => answer(
            arg(0)
                .parse()
                .map_err(io::Error::other)
                .and_then(|to| TcpStream::connect_timeout(&to, Duration::from_secs(10)).map(drop)),
        ),
        // A refused bind ends the try, so sending is then never tried; `tcp` covers what
        // goes out.
        "udp" => answer(
            UdpSocket::bind("127.0.0.1:0")
                .and_then(|socket| socket.send_to(b"probe", arg(0)).map(drop)),
        ),
        "resolve" => answer(arg(0).to_socket_addrs().map(drop)),
        "open" => {
            answer(std::fs::File::open(arg(0)).and_then(|mut f| f.read(&mut [0; 1]).map(drop)))
        }
        "stat" => answer(std::fs::metadata(arg(0)).map(drop)),
        // Without following a link.
        "lstat" => answer(std::fs::symlink_metadata(arg(0)).map(drop)),
        "list" => list(&arg(0)),
        "openat" => open_at(&arg(0), &arg(1)),
        "mkdir" => answer(std::fs::create_dir(arg(0))),
        "rename" => answer(std::fs::rename(arg(0), arg(1))),
        "delete" => answer(std::fs::remove_file(arg(0))),
        // Its own stdin, stdout and stderr: anything else opens a file or a pipe first,
        // whose refusal would be taken for the child's.
        "spawn" => answer(
            Command::new(arg(0))
                .args(args.iter().skip(1))
                .status()
                .and_then(|status| {
                    status
                        .success()
                        .then_some(())
                        .ok_or_else(|| io::Error::other(format!("ended with {status}")))
                }),
        ),
        "exec" => answer(Err(Command::new(arg(0)).exec())),
        "signal" => answer(terminate(number(0))),
        "signal-parent" => answer(terminate(u64::from(parent_id()))),
        // F_DUPFD_CLOEXEC, which the table's EINVAL is the answer of.
        "dup" => answer(io::stdin().as_fd().try_clone_to_owned().map(drop)),
        // dup(2) itself, for the record.
        "dup2" => answer(rustix::io::dup(io::stdin()).map(drop).map_err(Into::into)),
        "pid" => say(&format!("pid {}", std::process::id())),
        "wait" => {
            let _ = say("ready");
            answer(io::stdin().read_to_end(&mut Vec::new()).map(drop))
        }
        "spin" => {
            let _ = say("ready");
            let mut n = 0u64;
            loop {
                n = black_box(n.wrapping_add(1));
            }
        }
        "stand-in" => stand_in(&args),
        "fds" => fds(),
        // The names of its environment variables.
        "env" => {
            let names: Vec<String> = std::env::vars_os()
                .map(|(name, _)| name.to_string_lossy().into_owned())
                .collect();
            say(&format!("env {}", names.join(" ")))
        }
        "block" => answer(block(number(0)).map(|b| drop(black_box(b)))),
        "fill" => fill(&arg(0), number(1), number(2)),
        "crash" => crash(&arg(0)),
        _ => answer(Err(io::ErrorKind::InvalidInput.into())),
    }
}

fn say(line: &str) -> ExitCode {
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}").and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn answer(tried: io::Result<()>) -> ExitCode {
    match tried {
        Ok(()) => say("answer ok"),
        Err(e) => say(&format!(
            "answer errno {} {e}",
            e.raw_os_error().unwrap_or(-1)
        )),
    }
}

/// The names in `/`, or how many any other folder holds, on one line, and then the
/// answer. Only `/`'s are needed, and what the probes print may be passed on: the names
/// in `/Users` are the accounts of the Mac.
fn list(folder: &str) -> ExitCode {
    let names = std::fs::read_dir(folder).and_then(|entries| {
        entries
            .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<Vec<String>>>()
    });
    match names {
        Ok(names) => {
            let _ = say(&if folder == "/" {
                format!("names {}", names.join("/"))
            } else {
                format!("{} names", names.len())
            });
            answer(Ok(()))
        }
        Err(e) => answer(Err(e)),
    }
}

/// Opens `folder`, and then `file` relative to it. Says at which of the two it stopped.
fn open_at(folder: &str, file: &str) -> ExitCode {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY;
    let opened = match rustix::fs::open(folder, flags, Mode::empty()) {
        Ok(opened) => opened,
        Err(e) => {
            let _ = say("step 1");
            return answer(Err(e.into()));
        }
    };
    let _ = say("step 2");
    answer(
        rustix::fs::openat(&opened, file, OFlags::RDONLY, Mode::empty())
            .map(drop)
            .map_err(Into::into),
    )
}

fn terminate(pid: u64) -> io::Result<()> {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or(io::ErrorKind::InvalidInput)?;
    Ok(kill_process(pid, Signal::TERM)?)
}

fn both(value: u64) -> Rlimit {
    Rlimit {
        current: Some(value),
        maximum: Some(value),
    }
}

/// What section 1 has a worker do before its limits, as far as the probes need it.
fn as_worker(how: &str) -> Result<(), String> {
    match how {
        "" => return Ok(()),
        "exec" => {}
        "yes" => {
            // 0, 1, 2 and the one that the listing itself uses.
            let names = descriptors().map_err(|e| format!("/dev/fd cannot be read: {e}"))?;
            let usual = ["0", "1", "2"].iter().all(|n| names.iter().any(|m| m == n));
            if names.len() != 4 || !usual {
                return Err(format!("descriptors {}", names.join(" ")));
            }
            match io::stderr().write_all(b"x") {
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {}
                other => return Err(format!("stderr can be written: {other:?}")),
            }
        }
        _ => return Err(format!("worker={how}")),
    }
    // Last, because Rust's `exec` leaves SIGPIPE at its default when it fails.
    let error = Command::new("/usr/bin/true").exec();
    match error.raw_os_error() {
        // EPERM: the profile refused it.
        Some(1) => Ok(()),
        _ => Err(format!("exec: {error}")),
    }
}

/// Section 1's limits, each read back. `quiet` keeps the figure off stderr.
fn apply(which: &str, memory: u64, cpu: u64, quiet: bool) -> io::Result<()> {
    let mut wanted = match which {
        "all" => vec![
            (Resource::Nofile, 0),
            (Resource::Nproc, 0),
            (Resource::Cpu, cpu),
            (Resource::Core, 0),
        ],
        "cpu" => vec![(Resource::Cpu, cpu)],
        "" => Vec::new(),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    if which == "all" {
        let (mapped, calls) = mapped();
        if !quiet {
            eprintln!("address space mapped: {mapped} bytes, found in {calls} calls");
        }
        wanted.push((Resource::As, mapped.saturating_add(memory)));
    }
    for (resource, value) in wanted {
        setrlimit(resource, both(value))?;
        let read = getrlimit(resource);
        if read.current != Some(value) || read.maximum != Some(value) {
            return Err(io::Error::other(format!(
                "{resource:?} reads back as {read:?}, not {value}"
            )));
        }
    }
    Ok(())
}

/// The smallest address-space limit the kernel accepts, which is what is mapped, found by
/// halving on the soft limit with the hard one left alone; and how many calls it took.
fn mapped() -> (u64, u32) {
    let hard = getrlimit(Resource::As).maximum;
    let (mut low, mut high, mut calls) = (0u64, hard.unwrap_or(1 << 48), 0);
    while low < high {
        let middle = low + (high - low) / 2;
        let soft = Rlimit {
            current: Some(middle),
            maximum: hard,
        };
        calls += 1;
        if setrlimit(Resource::As, soft).is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    (low, calls)
}

/// Starts the rest of the line as a child and says so if it outlived it.
fn stand_in(command: &[String]) -> ExitCode {
    let Some((program, rest)) = command.split_first() else {
        return ExitCode::FAILURE;
    };
    match Command::new(program).args(rest).status() {
        Ok(status) => say(&format!(
            "stand-in alive, child {:?} {:?}",
            status.code(),
            status.signal()
        )),
        Err(e) => say(&format!("stand-in could not start: {e}")),
    }
}

/// The descriptors this process has, the listing's own among them.
fn fds() -> ExitCode {
    match descriptors() {
        Ok(names) => say(&format!("fds {}", names.join(" "))),
        Err(e) => answer(Err(e)),
    }
}

fn descriptors() -> io::Result<Vec<String>> {
    std::fs::read_dir("/dev/fd")?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

/// Every byte written, and not compressible.
fn scramble(bytes: &mut [u8], seed: &mut u64) {
    for chunk in bytes.chunks_mut(8) {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        chunk.copy_from_slice(&seed.to_le_bytes()[..chunk.len()]);
    }
}

fn block(size: u64) -> io::Result<Vec<u8>> {
    let size = usize::try_from(size).map_err(io::Error::other)?;
    let mut block = Vec::new();
    block
        .try_reserve_exact(size)
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    block.resize(size, 0);
    scramble(&mut block, &mut 0x9e37_79b9_7f4a_7c15);
    Ok(block)
}

/// Blocks of `size` until one is refused or `stop_at` bytes are held. `fallible` says
/// how much it was given and ends; `ordinary` allocates as a parser does.
fn fill(form: &str, size: u64, stop_at: u64) -> ExitCode {
    let size = usize::try_from(size).unwrap_or(1).max(1);
    let fallible = form == "fallible";
    let mut held: Vec<Vec<u8>> = Vec::new();
    let mut given = 0u64;
    let mut seed = 0x2545_f491_4f6c_dd1d;
    // Nothing is allocated once a block has been refused: the line's room, and the
    // buffer of stdout, are made now.
    let mut line = String::with_capacity(64);
    let _ = say("filling");
    while given < stop_at {
        let mut next = Vec::new();
        if fallible {
            if held.len() == held.capacity() && held.try_reserve(held.len().max(1024)).is_err() {
                break;
            }
            if next.try_reserve_exact(size).is_err() {
                break;
            }
        }
        next.resize(size, 0);
        scramble(&mut next, &mut seed);
        given += size as u64;
        held.push(next);
    }
    let total = given + (held.len() * size_of::<Vec<u8>>()) as u64;
    black_box(&held);
    held.clear();
    // Unbuffered and without allocating, so it is there whatever comes next.
    eprintln!("the loop ended with {total} bytes");
    let _ = write!(line, "given {total}");
    say(&line)
}

/// Recurses until the stack is used up, with a copy of `held` in every frame.
#[inline(never)]
fn overflow(depth: u64, held: &[u8; MARKER]) -> u64 {
    let frame = *black_box(held);
    // Never true, which the compiler is not let see.
    if black_box(depth) == u64::MAX {
        return 0;
    }
    overflow(depth + 1, &frame) + u64::from(black_box(&frame)[0])
}

/// Reads the marker from stdin, holds it on the heap, on the stack and in the values it
/// computes with, and then ends as `how` says.
fn crash(how: &str) -> ExitCode {
    let mut heap = vec![0u8; MARKER];
    if io::stdin().lock().read_exact(&mut heap).is_err() {
        return ExitCode::FAILURE;
    }
    let mut stack = [0u8; MARKER];
    stack.copy_from_slice(&heap);
    black_box((&heap, &stack));
    if how != "loop" {
        // Said before the values are loaded: whoever cannot read stderr then knows that
        // the end came after this.
        let _ = say("crashing");
    }
    let mut words = [0u64; MARKER / 8];
    for (word, bytes) in words.iter_mut().zip(stack.chunks_exact(8)) {
        *word = u64::from_le_bytes(bytes.try_into().unwrap_or_default());
    }
    let [a, b, c, d, e, f, g, h] = black_box(words);
    match how {
        "alloc" => {
            let block = Vec::<u8>::with_capacity(isize::MAX as usize);
            black_box((&block, a, b, c, d, e, f, g, h));
        }
        "overflow" => {
            let deep = overflow(0, &stack);
            black_box((deep, a, b, c, d, e, f, g, h));
        }
        // Computes with the marker until it is ended from outside.
        "loop" => {
            let _ = say("ready");
            loop {
                black_box(a);
                black_box(b);
                black_box(c);
                black_box(d);
                black_box(e);
                black_box(f);
                black_box(g);
                black_box(h);
            }
        }
        _ => {}
    }
    black_box((&heap, &stack));
    ExitCode::FAILURE
}
