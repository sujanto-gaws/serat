//! The test child (tasks #244 and #256): it extracts nothing and is not shipped.
//!
//! Run under its own name it is the sandbox spike: it confines itself, then does what
//! its first argument says, so the tests can watch the sandbox stop it. Run through a
//! link called `serat-extract-<format>` it speaks `contracts/extractor.rs` to the
//! supervisor, well or badly as the name of the link's directory says (the supervisor
//! passes no argument and no environment). The real workers are the other binaries.

#![forbid(unsafe_code)]

// Nested and not named with `path`: tests/unsafe_rule.rs counts those.
#[cfg(target_os = "macos")]
mod spike {
    pub mod macos;
}
#[path = "spike/protocol.rs"]
mod protocol;

use std::io::{self, Read, Write};
use std::net::ToSocketAddrs;
use std::process::ExitCode;
use std::time::Duration;

use serat_extract_worker::contract::{EXIT_FAILED, Limits};
use serat_extract_worker::sandbox::confine;

#[cfg(target_os = "macos")]
use spike::macos;

/// What stdin holds, on the heap and its first bytes on the stack, after saying how much
/// that is: what a parser holds of a document when it crashes. A small dump has the stack
/// and not the heap.
#[cfg(windows)]
fn holding() -> io::Result<(String, [u8; 256])> {
    let mut held = String::new();
    io::stdin().read_to_string(&mut held)?;
    writeln!(io::stdout(), "holding {}", held.len())?;
    io::stdout().flush()?;
    let mut on_stack = [0u8; 256];
    for (to, from) in on_stack.iter_mut().zip(held.bytes()) {
        *to = from;
    }
    Ok((held, *std::hint::black_box(&on_stack)))
}

/// Recurses until the stack is used up, with a copy of `held` in every frame.
#[cfg(windows)]
#[inline(never)]
fn overflow(depth: u64, held: &[u8; 256]) -> u64 {
    let frame = *std::hint::black_box(held);
    // Never true, which the compiler is not let see.
    if std::hint::black_box(depth) == u64::MAX {
        return 0;
    }
    overflow(depth + 1, &frame) + u64::from(std::hint::black_box(&frame)[0])
}

fn main() -> ExitCode {
    if let Some(code) = protocol::run_if_linked() {
        return code;
    }
    // The macOS probes (#445) have their own arguments.
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).as_deref() == Some("mac") {
        return macos::run();
    }
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    let memory = args
        .next()
        .and_then(|bytes| bytes.parse().ok())
        .unwrap_or_else(|| Limits::default().memory_bytes);
    let target = args.next().unwrap_or_default();

    // Things the next two modes prepare while they still may, so that the call under
    // test is the only forbidden one.
    #[cfg(unix)]
    let socket = std::os::unix::net::UnixDatagram::unbound();
    let file = std::env::current_exe().and_then(std::fs::File::open);

    // `-unconfined` modes are the tests' control arm. A `-confirm` mode is run outside a
    // container, asks to be confined and is refused: on Windows it then has the error
    // mode a worker sets on itself, and nothing else of the confinement (#258).
    let mode = if let Some(mode) = mode.strip_suffix("-unconfined") {
        mode
    } else if let Some(mode) = mode.strip_suffix("-confirm") {
        if confine(memory).is_ok() {
            return ExitCode::from(EXIT_FAILED as u8);
        }
        mode
    } else {
        if confine(memory).is_err() {
            return ExitCode::from(EXIT_FAILED as u8);
        }
        mode.as_str()
    };

    let done: io::Result<()> = match mode {
        "read" => {
            let mut input = Vec::new();
            io::stdin()
                .read_to_end(&mut input)
                .and_then(|_| writeln!(io::stdout(), "{}", input.len()))
        }
        "open" => std::fs::File::open("/proc/self/status").map(drop),
        "socket" => std::net::UdpSocket::bind("127.0.0.1:0").map(drop),
        #[cfg(unix)]
        "connect" => socket.map(|socket| {
            // Nothing listens there: unconfined, the call returns an error.
            drop(socket.connect("/nonexistent"));
        }),
        "read-other-fd" => file.and_then(|mut file| file.read(&mut [0; 1]).map(drop)),
        "allocate" => {
            // EOF comes only after the parent's limit is on: allocate after it.
            io::stdin().read_to_end(&mut Vec::new()).and_then(|_| {
                let block = vec![1u8; usize::try_from(memory).unwrap_or(usize::MAX)];
                writeln!(io::stdout(), "{}", std::hint::black_box(&block).len())
            })
        }
        // A small allocation under the same cap first, so that the end which follows is
        // the cap's and not any abort.
        #[cfg(windows)]
        "allocate-after-small" => io::stdin().read_to_end(&mut Vec::new()).and_then(|_| {
            let bytes = usize::try_from(memory).unwrap_or(usize::MAX);
            for size in [bytes / 8, bytes] {
                let block = vec![1u8; size];
                writeln!(io::stdout(), "{}", std::hint::black_box(&block).len())?;
                io::stdout().flush()?;
            }
            Ok(())
        }),
        // Ends as a worker past its memory cap does, holding what it was sent, so that
        // crash reports can be searched for it (#375). Confined or not, the allocation
        // cannot be met.
        #[cfg(windows)]
        "abort-holding" => holding().map(|(held, on_stack)| {
            let block = Vec::<u8>::with_capacity(isize::MAX as usize);
            std::hint::black_box((&block, &held, &on_stack));
        }),
        // The same by an ordinary fault, which takes another way through Windows than the
        // fast fail of an abort (#258).
        #[cfg(windows)]
        "overflow-holding" => holding().map(|(held, on_stack)| {
            let deep = overflow(0, &on_stack);
            std::hint::black_box((&held, deep));
        }),
        // The names of the environment variables it was given.
        #[cfg(windows)]
        "env" => {
            let mut names: Vec<String> = std::env::vars_os()
                .map(|(name, _)| name.to_string_lossy().into_owned())
                .collect();
            names.sort();
            writeln!(io::stdout(), "{}", names.join(","))
        }
        // Another worker of the same container, by process id: may it be asked about,
        // and may it be ended?
        #[cfg(windows)]
        "open-process" => {
            use win_custody::{Process, ProcessAccess};
            let pid = target.parse().map_err(io::Error::other);
            pid.and_then(|pid| {
                report(Process::open(pid, ProcessAccess::QueryLimited))?;
                report(Process::open(pid, ProcessAccess::Terminate))
            })
        }
        // A worker turns a parser's panic into an answer, so unwinding must not
        // need a call the list lacks.
        "panic" => {
            std::panic::set_hook(Box::new(|_| {}));
            std::panic::catch_unwind(|| panic!("expected"))
                .err()
                .map(drop)
                .ok_or_else(|| io::ErrorKind::Other.into())
        }
        // The probes of the Windows confinement (#258): each says whether it could.
        // On Linux the allow-list kills before there is anything to say.
        "connect-tcp" => report(
            target
                .parse()
                .map_err(io::Error::other)
                .and_then(|to| std::net::TcpStream::connect_timeout(&to, Duration::from_secs(10))),
        ),
        "resolve" => report(target.to_socket_addrs().map(Iterator::count)),
        "read-file" => report(std::fs::read(&target)),
        "write-file" => report(std::fs::write(&target, b"probe")),
        "spawn" => report(
            std::process::Command::new(&target)
                .args(["/d", "/c", "exit", "7"])
                .status()
                .and_then(|status| match status.code() {
                    Some(7) => Ok(status),
                    _ => Err(io::Error::other(format!("ended with {status}"))),
                }),
        ),
        "hang" => loop {
            std::hint::spin_loop();
        },
        _ => Err(io::ErrorKind::InvalidInput.into()),
    };
    if done.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// One line on whether the thing under test was allowed, and if not, what said so.
fn report<T>(tried: io::Result<T>) -> io::Result<()> {
    let line = match tried {
        Ok(_) => "allowed".to_owned(),
        Err(e) => format!("denied: {:?} (os {:?}) {e}", e.kind(), e.raw_os_error()),
    };
    writeln!(io::stdout(), "{line}")
}
