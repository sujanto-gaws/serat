//! The test child (tasks #244 and #256): it extracts nothing and is not shipped.
//!
//! Run under its own name it is the sandbox spike: it confines itself, then does what
//! its first argument says, so the tests can watch the sandbox stop it. Run through a
//! link called `serat-extract-<format>` it speaks `contracts/extractor.rs` to the
//! supervisor, well or badly as the name of the link's directory says (the supervisor
//! passes no argument and no environment). The real workers are the other binaries.

#[path = "spike/protocol.rs"]
mod protocol;

use std::io::{self, Read, Write};
use std::process::ExitCode;

use serat_extract_worker::contract::{EXIT_FAILED, Limits};
use serat_extract_worker::sandbox::confine;

fn main() -> ExitCode {
    if let Some(code) = protocol::run_if_linked() {
        return code;
    }
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    let memory = args
        .next()
        .and_then(|bytes| bytes.parse().ok())
        .unwrap_or_else(|| Limits::default().memory_bytes);

    // Things the next two modes prepare while they still may, so that the call under
    // test is the only forbidden one.
    #[cfg(unix)]
    let socket = std::os::unix::net::UnixDatagram::unbound();
    let file = std::env::current_exe().and_then(std::fs::File::open);

    // `-unconfined` modes are the tests' control arm.
    let mode = match mode.strip_suffix("-unconfined") {
        Some(mode) => mode,
        None => {
            if confine(memory).is_err() {
                return ExitCode::from(EXIT_FAILED as u8);
            }
            mode.as_str()
        }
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
        // A worker turns a parser's panic into an answer, so unwinding must not
        // need a call the list lacks.
        "panic" => {
            std::panic::set_hook(Box::new(|_| {}));
            std::panic::catch_unwind(|| panic!("expected"))
                .err()
                .map(drop)
                .ok_or_else(|| io::ErrorKind::Other.into())
        }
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
