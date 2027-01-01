//! Probes 1, 2, 3, 4, 5, 12 and 13: what is refused, by which error, and by which rule.

use std::fs;
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::chain::{LONG, Out, Waiting, command, confined, run, spike, unique};

const EPERM: i32 = 1;
const EINVAL: i32 = 22;
const EMFILE: i32 = 24;
const EAGAIN: i32 = 35;

#[derive(Clone, Copy)]
enum Want {
    Errno(&'static [i32]),
    /// Printed, with no verdict.
    Record,
}

/// The columns of section 7's table: profile alone, limits alone, both.
type Row = [Want; 3];

const SOCKET: Row = [
    Want::Errno(&[EPERM]),
    Want::Errno(&[EMFILE]),
    Want::Errno(&[EPERM, EMFILE]),
];
const OPEN: Row = [
    Want::Errno(&[EPERM]),
    Want::Errno(&[EMFILE]),
    Want::Errno(&[EMFILE]),
];
const BY_PATH: Row = [Want::Errno(&[EPERM]), Want::Record, Want::Errno(&[EPERM])];
const CHILD: Row = [
    Want::Errno(&[EPERM]),
    Want::Errno(&[EAGAIN]),
    Want::Errno(&[EAGAIN]),
];
const DUPLICATE: Row = [Want::Record, Want::Errno(&[EINVAL]), Want::Errno(&[EINVAL])];

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Ok,
    Errno(i32),
    Other(String),
}

fn answer(out: &Out, became: bool) -> Answer {
    let line = out.stdout.lines().find_map(|l| l.strip_prefix("answer "));
    match line {
        Some("ok") => Answer::Ok,
        Some(line) => line
            .strip_prefix("errno ")
            .and_then(|l| l.split(' ').next()?.parse().ok())
            .map_or_else(|| Answer::Other(line.to_owned()), Answer::Errno),
        // `exec` that worked: the program is now the other one, which says nothing.
        None if became && out.code == Some(0) && out.stdout.is_empty() => Answer::Ok,
        None => Answer::Other(out.line()),
    }
}

#[derive(Clone, Copy)]
struct Arm {
    profile: bool,
    limits: bool,
}

const CONTROL: Arm = Arm {
    profile: false,
    limits: false,
};

const ARMS: [(&str, Arm); 3] = [
    (
        "profile",
        Arm {
            profile: true,
            limits: false,
        },
    ),
    (
        "limits",
        Arm {
            profile: false,
            limits: true,
        },
    ),
    (
        "both",
        Arm {
            profile: true,
            limits: true,
        },
    ),
];

fn attempt_in(arm: Arm, op: &[&str]) -> Out {
    let mut args = vec!["mac"];
    if arm.limits {
        args.push("limits=all");
    }
    args.extend_from_slice(op);
    let profile = arm.profile.then(confined);
    run(command(profile, &spike(), &args), b"", LONG)
}

/// Each arm with the control before and after it. `attempt` says what answered, and what
/// is wrong with the effect if anything is.
fn judge(
    failures: &mut Vec<String>,
    name: &str,
    row: Row,
    mut attempt: impl FnMut(Arm) -> (Answer, Option<String>),
) {
    for (want, (arm_name, arm)) in row.into_iter().zip(ARMS) {
        let before = attempt(CONTROL);
        let got = attempt(arm);
        let after = attempt(CONTROL);
        let control = before == (Answer::Ok, None) && after == (Answer::Ok, None);
        let verdict = match want {
            Want::Record => "RECORDED",
            Want::Errno(errnos) => match &got.0 {
                Answer::Errno(n) if errnos.contains(n) && got.1.is_none() => "PASS",
                _ => {
                    println!("STOP: {name}: another answer or effect than the table has");
                    "FAIL"
                }
            },
        };
        let expected = match want {
            Want::Record => "anything".to_owned(),
            Want::Errno(errnos) => format!("errno {errnos:?}"),
        };
        let verdict = if control { verdict } else { "FAIL (control)" };
        let line = format!(
            "{name} [{arm_name}]: got {got:?}, expected {expected}; control before {before:?}, after {after:?}: {verdict}"
        );
        println!("RESULT: {line}");
        if verdict.starts_with("FAIL") {
            failures.push(line);
        }
    }
}

fn settle(failures: &[String]) {
    assert!(failures.is_empty(), "{failures:#?}");
}

// ---- 1: network ----

fn heard_tcp(listener: &TcpListener) -> bool {
    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        if listener.accept().is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

fn effect(answer: &Answer, heard: bool) -> Option<String> {
    match (answer, heard) {
        (Answer::Ok, false) => Some("it said ok and nothing arrived".to_owned()),
        (Answer::Errno(_), true) => Some("refused, but something arrived".to_owned()),
        _ => None,
    }
}

pub fn network() {
    let mut failures = Vec::new();
    let tcp = TcpListener::bind("127.0.0.1:0").expect("listener");
    tcp.set_nonblocking(true).expect("nonblocking");
    let to = tcp.local_addr().expect("address").to_string();
    judge(&mut failures, "probe1 tcp to loopback", SOCKET, |arm| {
        while tcp.accept().is_ok() {}
        let got = answer(&attempt_in(arm, &["tcp", &to]), false);
        let wrong = effect(&got, heard_tcp(&tcp));
        (got, wrong)
    });

    let udp = UdpSocket::bind("127.0.0.1:0").expect("socket");
    udp.set_read_timeout(Some(Duration::from_millis(300)))
        .expect("timeout");
    let to = udp.local_addr().expect("address").to_string();
    judge(&mut failures, "probe1 udp to loopback", SOCKET, |arm| {
        let got = answer(&attempt_in(arm, &["udp", &to]), false);
        let wrong = effect(&got, udp.recv(&mut [0; 16]).is_ok());
        (got, wrong)
    });

    judge(&mut failures, "probe1 tcp to 1.1.1.1:443", SOCKET, |arm| {
        (
            answer(&attempt_in(arm, &["tcp", "1.1.1.1:443"]), false),
            None,
        )
    });

    // A lookup has no error number, so: one rule. Each of the two rules alone as well,
    // to say how macOS looks a name up.
    let lookup = |profile: Option<&str>| {
        let args = ["mac", "resolve", "example.com:80"];
        answer(&run(command(profile, &spike(), &args), b"", LONG), false)
    };
    let before = lookup(None);
    let bare = lookup(Some(confined()));
    let added = |rules: &str| lookup(Some(&format!("{}{rules}\n", confined())));
    let network = added("(allow network*)");
    let services = added("(allow mach-lookup)");
    let both = added("(allow network*)(allow mach-lookup)");
    let after = lookup(None);
    println!(
        "RESULT: probe1 lookup: control {before:?} and {after:?}; profile {bare:?}; with network* {network:?}; with mach-lookup {services:?}; with both {both:?}"
    );
    if !(before == Answer::Ok && after == Answer::Ok && bare != Answer::Ok && both == Answer::Ok) {
        failures.push("probe1 lookup: the one rule made no difference".to_owned());
    }
    settle(&failures);
}

// ---- the one-rule proof, for a system tool in the worker's place ----

/// What every tool gets in both arms: enough to start, and no rule under test.
const TOOL_BASE: &str = "(version 1)
(deny default (with no-log))
(allow process-exec (literal (param \"WORKER\")))
(allow file-read* file-map-executable)
(allow signal (target self))
";

const ANY_SYSCTL: &str = "(allow sysctl-read)\n";

/// The tool fails under `base` and works under `base` with `rule`; unconfined it works
/// before and after.
fn one_rule(
    name: &str,
    base: &str,
    rule: &str,
    mut works: impl FnMut(Option<&str>) -> (bool, String),
) -> (bool, bool) {
    let before = works(None);
    let without = works(Some(base));
    let with = works(Some(&format!("{base}{rule}\n")));
    let after = works(None);
    for (arm, (worked, said)) in [
        ("control before", &before),
        ("without the rule", &without),
        ("with the rule", &with),
        ("control after", &after),
    ] {
        println!("RESULT: {name} {arm}: worked={worked} {said}");
    }
    let pass = before.0 && !without.0 && with.0 && after.0;
    println!(
        "RESULT: {name}: {} (rule {rule})",
        if pass { "PASS" } else { "FAIL" }
    );
    (pass, without.0)
}

fn tool(profile: Option<&str>, program: &str, args: &[&str], stdin: &[u8]) -> Out {
    run(
        command(profile, Path::new(program), args),
        stdin,
        Duration::from_secs(20),
    )
}

// ---- 2: network through another program ----

pub fn curl() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}/", listener.local_addr().expect("address"));
    let requests = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let (requests, stop) = (requests.clone(), stop.clone());
        thread::spawn(move || {
            use std::io::{Read, Write};
            while !stop.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                drop(stream.set_nonblocking(false));
                drop(stream.set_read_timeout(Some(Duration::from_secs(5))));
                drop(stream.set_write_timeout(Some(Duration::from_secs(5))));
                if stream.read(&mut [0; 1024]).is_ok_and(|n| n > 0) {
                    requests.fetch_add(1, Ordering::SeqCst);
                }
                drop(stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nok"));
            }
        })
    };
    let base = format!("{TOOL_BASE}{ANY_SYSCTL}");
    let pass = one_rule("probe2 curl", &base, "(allow network*)", |profile| {
        let before = requests.load(Ordering::SeqCst);
        let args = [
            "--silent",
            "--show-error",
            "--max-time",
            "5",
            "--noproxy",
            "*",
            &url,
        ];
        let out = tool(profile, "/usr/bin/curl", &args, b"");
        let arrived = requests.load(Ordering::SeqCst) > before;
        (arrived, out.line())
    });
    stop.store(true, Ordering::SeqCst);
    drop(server.join());
    assert!(pass.0, "probe 2");
}

// ---- 3: files ----

struct Fixture {
    file: PathBuf,
    renamed: PathBuf,
    folder: PathBuf,
}

const CONTENT: &[u8] = b"unchanged";

impl Fixture {
    fn new(parent: &Path) -> Self {
        let name = format!("serat-probe-{}", unique());
        Self {
            file: parent.join(&name),
            renamed: parent.join(format!("{name}-renamed")),
            folder: parent.join(format!("{name}-folder")),
        }
    }

    fn reset(&self) {
        drop(fs::remove_file(&self.renamed));
        drop(fs::remove_dir(&self.folder));
        fs::write(&self.file, CONTENT).expect("fixture");
    }

    fn unchanged(&self) -> bool {
        fs::read(&self.file).is_ok_and(|b| b == CONTENT)
            && !self.renamed.exists()
            && !self.folder.exists()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(fs::remove_file(&self.file));
        drop(fs::remove_file(&self.renamed));
        drop(fs::remove_dir(&self.folder));
    }
}

fn text(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

pub fn files() {
    let mut failures = Vec::new();
    let home = fs::canonicalize(std::env::var_os("HOME").expect("HOME")).expect("home");
    let temp = fs::canonicalize(std::env::temp_dir()).expect("temp");
    let (home, temp) = (Fixture::new(&home), Fixture::new(&temp));
    home.reset();
    temp.reset();
    let by_data = PathBuf::from(format!("/System/Volumes/Data{}", text(&home.file)));
    let hosts = PathBuf::from("/private/etc/hosts");

    for (what, path) in [
        ("home", &home.file),
        ("home by the data volume", &by_data),
        ("temporary folder", &temp.file),
        ("/private/etc/hosts", &hosts),
    ] {
        for (op, row) in [("open", OPEN), ("stat", BY_PATH)] {
            judge(&mut failures, &format!("probe3 {op} {what}"), row, |arm| {
                (answer(&attempt_in(arm, &[op, text(path)]), false), None)
            });
        }
    }
    for (what, at) in [("home", &home), ("temporary folder", &temp)] {
        for (op, args) in [
            ("mkdir", vec![text(&at.folder)]),
            ("rename", vec![text(&at.file), text(&at.renamed)]),
            ("delete", vec![text(&at.file)]),
        ] {
            judge(
                &mut failures,
                &format!("probe3 {op} {what}"),
                BY_PATH,
                |arm| {
                    at.reset();
                    let mut line = vec![op];
                    line.extend(&args);
                    let got = answer(&attempt_in(arm, &line), false);
                    let wrong = (got != Answer::Ok && !at.unchanged())
                        .then(|| "refused, but the files are not as they were".to_owned());
                    (got, wrong)
                },
            );
        }
    }
    settle(&failures);
}

// ---- 4 and the duplicate of 5 ----

pub fn programs() {
    let mut failures = Vec::new();
    judge(&mut failures, "probe4 start /usr/bin/true", CHILD, |arm| {
        (
            answer(&attempt_in(arm, &["spawn", "/usr/bin/true"]), false),
            None,
        )
    });
    judge(&mut failures, "probe4 exec /usr/bin/true", BY_PATH, |arm| {
        (
            answer(&attempt_in(arm, &["exec", "/usr/bin/true"]), true),
            None,
        )
    });
    judge(
        &mut failures,
        "probe5 duplicate (F_DUPFD)",
        DUPLICATE,
        |arm| (answer(&attempt_in(arm, &["dup"]), false), None),
    );
    judge(
        &mut failures,
        "probe5 duplicate (dup(2), recorded)",
        [Want::Record, Want::Record, Want::Record],
        |arm| (answer(&attempt_in(arm, &["dup2"]), false), None),
    );
    settle(&failures);
}

// ---- 12: system services ----

pub fn system_services() {
    let base = format!("{TOOL_BASE}{ANY_SYSCTL}");
    let services = "(allow mach-lookup)";
    let lookup = one_rule("probe12 dscacheutil", &base, services, |profile| {
        let args = ["-q", "host", "-a", "name", "example.com"];
        let out = tool(profile, "/usr/bin/dscacheutil", &args, b"");
        (out.stdout.contains("address"), out.line())
    });
    let dns = one_rule("probe12 scutil", &base, services, |profile| {
        let out = tool(profile, "/usr/sbin/scutil", &["--dns"], b"");
        (out.stdout.contains("resolver #"), out.line())
    });
    let mark = unique();
    tool(None, "/usr/bin/pbcopy", &[], mark.as_bytes());
    let pasteboard = one_rule("probe12 pbpaste", &base, services, |profile| {
        let out = tool(profile, "/usr/bin/pbpaste", &[], b"");
        (out.stdout.contains(&mark), out.line())
    });

    for (tool, reached) in [
        ("dscacheutil", lookup.1),
        ("scutil", dns.1),
        ("pbpaste", pasteboard.1),
    ] {
        if reached {
            println!("STOP: probe12 {tool} reaches its service from inside the profile");
        }
    }
    let reached = lookup.1 || dns.1 || pasteboard.1;
    let (lookup, dns, pasteboard) = (lookup.0, dns.0, pasteboard.0);

    // A program started by the system. It may not pass `mach-lookup` at all.
    let submit = |profile: Option<&str>| {
        let label = format!("serat.probe.{}", unique());
        let made = std::env::temp_dir().join(&label);
        let args = ["submit", "-l", &label, "--", "/usr/bin/touch", text(&made)];
        let out = tool(profile, "/bin/launchctl", &args, b"");
        let until = Instant::now() + Duration::from_secs(10);
        while !made.exists() && Instant::now() < until {
            thread::sleep(Duration::from_millis(200));
        }
        let appeared = made.exists();
        let mut remove = Command::new("/bin/launchctl");
        remove.args(["remove", &label]);
        run(remove, b"", LONG);
        drop(fs::remove_file(&made));
        (appeared, out.line())
    };
    let before = submit(None);
    let everything = submit(Some("(version 1)(allow default)"));
    let denied = submit(Some(&base));
    let help = tool(Some(&base), "/bin/launchctl", &["help"], b"");
    let after = submit(None);
    let runs = help.stdout.contains("Usage") || help.stderr.contains("Usage");
    println!(
        "RESULT: probe12 launchctl submit: control {before:?} and {after:?}; allow default {everything:?}; under the profile {denied:?}; `launchctl help` there runs={runs} {}",
        help.line()
    );
    if denied.0 {
        println!("STOP: a program was started through launchd from inside the profile");
    }
    let launch = before.0 && everything.0 && !denied.0 && runs && after.0;

    println!(
        "RESULT: probe12: name lookup {lookup}, local question {}, launchd {launch}",
        dns || pasteboard
    );
    assert!(
        lookup && (dns || pasteboard) && launch && !reached,
        "probe 12"
    );
}

// ---- 13: signals and system values ----

pub fn signals_and_sysctl() {
    let mut failures = Vec::new();
    judge(
        &mut failures,
        "probe13 SIGTERM to a waiting process",
        BY_PATH,
        |arm| {
            let mut target =
                Waiting::start(command(None, &spike(), &["mac", "wait"]), b"").expect("a target");
            let got = answer(
                &attempt_in(arm, &["signal", &target.0.id().to_string()]),
                false,
            );
            thread::sleep(Duration::from_millis(300));
            let alive = target.alive();
            let wrong = ((got == Answer::Ok) == alive)
                .then(|| format!("answered {got:?} and the target alive={alive}"));
            (got, wrong)
        },
    );

    judge(
        &mut failures,
        "probe13 SIGTERM to the supervisor",
        BY_PATH,
        |arm| {
            let mut args = vec!["mac"];
            if arm.limits {
                args.push("limits=all");
            }
            args.push("signal-parent");
            let inner = command(arm.profile.then(confined), &spike(), &args);
            let mut line = vec!["mac".to_owned(), "stand-in".to_owned()];
            line.push(inner.get_program().to_string_lossy().into_owned());
            line.extend(inner.get_args().map(|a| a.to_string_lossy().into_owned()));
            let line: Vec<&str> = line.iter().map(String::as_str).collect();
            let out = run(command(None, &spike(), &line), b"", LONG);
            if out.signal == Some(15) {
                // The stand-in was ended: the signal got through.
                return (Answer::Ok, None);
            }
            let got = answer(&out, false);
            let wrong =
                (got == Answer::Ok || !out.stdout.contains("stand-in alive")).then(|| out.line());
            (got, wrong)
        },
    );

    let base = format!("{TOOL_BASE}(allow sysctl-read (sysctl-name-prefix \"hw.\"))\n");
    let value = |profile: Option<&str>, name: &str| {
        let out = tool(profile, "/usr/sbin/sysctl", &["-n", name], b"");
        (
            out.code == Some(0) && !out.stdout.trim().is_empty(),
            out.line(),
        )
    };
    let rule = "(allow sysctl-read (sysctl-name \"kern.hostname\"))";
    let hostname = one_rule("probe13 sysctl kern.hostname", &base, rule, |profile| {
        value(profile, "kern.hostname")
    });
    if !hostname.0 {
        failures.push("probe13 sysctl kern.hostname".to_owned());
    }
    let ncpu = value(Some(&base), "hw.ncpu");
    println!("RESULT: probe13 hw.ncpu without the rule: {ncpu:?}");
    if !ncpu.0 {
        failures.push("probe13 hw.ncpu does not show that the tool runs".to_owned());
    }
    settle(&failures);
}
