//! Probes 1, 2, 3, 4, 5, 12 and 13: what is refused, by which error, and by which rule.

use std::fs;
use std::net::{TcpListener, UdpSocket};
use std::os::unix::fs::MetadataExt;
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
const DUP2: Row = [Want::Record, Want::Errno(&[EMFILE]), Want::Errno(&[EMFILE])];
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
    attempt_with(arm, "", op)
}

/// The same, with `added` to the profile in the arms that have it.
fn attempt_with(arm: Arm, added: &str, op: &[&str]) -> Out {
    let mut args = vec!["mac"];
    if arm.limits {
        args.push("limits=all");
    }
    args.extend_from_slice(op);
    let profile = arm.profile.then(|| format!("{}{added}\n", confined()));
    run(command(profile.as_deref(), &spike(), &args), b"", LONG)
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

    // A lookup has no error number, and one rule did not let it through: so the proof
    // turned round. What it says is printed, its error text included.
    let lookup = |what: &str, profile: Option<&str>, limits: bool| {
        let mut args = vec!["mac"];
        if limits {
            args.push("limits=all");
        }
        args.extend(["resolve", "example.com:80"]);
        let out = run(command(profile, &spike(), &args), b"", LONG);
        println!("RESULT: probe1 lookup {what}: {}", out.line());
        answer(&out, false)
    };
    // A refusal is the program saying that the lookup failed: one that did not start,
    // crashed or was killed proves nothing.
    let refused = |got: &Answer| matches!(got, Answer::Errno(_));
    let denied = |rules: &str| format!("{ALLOW_ALL}{rules}\n");
    let before = lookup("control before", None, false);
    let everything = lookup("under (allow default)", Some(ALLOW_ALL), false);
    let both = denied("(deny network*)(deny mach-lookup)");
    let both = lookup("with both denied", Some(&both), false);
    lookup(
        "with network* denied",
        Some(&denied("(deny network*)")),
        false,
    );
    lookup(
        "with mach-lookup denied",
        Some(&denied("(deny mach-lookup)")),
        false,
    );
    lookup("with the limits alone", None, true);
    let ours = lookup("under our profile", Some(confined()), false);
    let after = lookup("control after", None, false);
    if both == Answer::Ok {
        println!("STOP: probe1 a name is found with the network and the services denied");
    }
    let works = [before, everything, after].iter().all(|a| *a == Answer::Ok);
    if !(works && refused(&both) && refused(&ours)) {
        failures.push("probe1 lookup: the proof turned round does not hold".to_owned());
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

const ALLOW_ALL: &str = "(version 1)(allow default)\n";

struct Turned {
    pass: bool,
    /// It worked under our own profile.
    ours: bool,
    /// All that the proof asks but the failure under the denial alone.
    but_the_denial: bool,
}

/// The one-rule proof turned round: the tool works where everything is allowed, fails
/// with only `denial` more, and fails under our own profile, which allows none of it.
fn turned_round(
    name: &str,
    denial: &str,
    mut works: impl FnMut(Option<&str>) -> (bool, String),
) -> Turned {
    let denied = format!("{ALLOW_ALL}{denial}\n");
    let before = works(None);
    let everything = works(Some(ALLOW_ALL));
    let without = works(Some(&denied));
    let ours = works(Some(confined()));
    let after = works(None);
    for (arm, (worked, said)) in [
        ("control before", &before),
        ("under (allow default)", &everything),
        ("with the denial", &without),
        ("under our profile", &ours),
        ("control after", &after),
    ] {
        println!("RESULT: {name} turned round, {arm}: worked={worked} {said}");
    }
    let but_the_denial = before.0 && everything.0 && !ours.0 && after.0;
    let pass = but_the_denial && !without.0;
    println!(
        "RESULT: {name} turned round: {} (denial {denial})",
        if pass { "PASS" } else { "FAIL" }
    );
    Turned {
        pass,
        ours: ours.0,
        but_the_denial,
    }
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
    // Without this the C library hides the kernel's error for a child (section 8).
    let seen = "(allow file-read-metadata (literal \"/usr/bin/true\"))";
    for (name, op, row, became) in [
        ("probe4 start /usr/bin/true", "spawn", CHILD, false),
        ("probe4 exec /usr/bin/true", "exec", BY_PATH, true),
    ] {
        judge(&mut failures, name, row, |arm| {
            let out = attempt_with(arm, seen, &[op, "/usr/bin/true"]);
            (answer(&out, became), None)
        });
        for (arm_name, arm) in ARMS {
            if arm.profile {
                let got = answer(&attempt_in(arm, &[op, "/usr/bin/true"]), became);
                println!("RESULT: {name} [{arm_name}] without the added line: {got:?}");
            }
        }
    }
    // The worker's own file may be executed, so only the missing `process-fork` can
    // refuse a child made from it. Its metadata is added for the same reason as above.
    let own = fs::canonicalize(spike()).expect("the test program");
    let seen_own = format!("(allow file-read-metadata (literal \"{}\"))", text(&own));
    judge(
        &mut failures,
        "probe4 start the worker's own file",
        CHILD,
        |arm| {
            let out = attempt_with(arm, &seen_own, &["spawn", text(&own), "mac", "pid"]);
            let got = answer(&out, false);
            // The child says its process id, and only a child that ran does.
            let ran = out.stdout.lines().any(|l| l.starts_with("pid "));
            let wrong = ((got == Answer::Ok) != ran)
                .then(|| format!("answered {got:?}, a second process ran={ran}"));
            (got, wrong)
        },
    );
    for (arm_name, arm) in ARMS {
        if arm.profile {
            let out = attempt_in(arm, &["spawn", text(&own), "mac", "pid"]);
            let got = answer(&out, false);
            println!("RESULT: probe4 own file [{arm_name}] without the added line: {got:?}");
        }
    }
    judge(
        &mut failures,
        "probe5 duplicate (F_DUPFD)",
        DUPLICATE,
        |arm| (answer(&attempt_in(arm, &["dup"]), false), None),
    );
    judge(&mut failures, "probe5 duplicate (dup(2))", DUP2, |arm| {
        (answer(&attempt_in(arm, &["dup2"]), false), None)
    });
    settle(&failures);
}

// ---- 14: the top folder ----

/// Places below `/` that must not be readable, besides every name the control finds.
const BELOW: [&str; 4] = [
    "/Users/Shared",
    "/private/etc",
    "/private/var",
    "/System/Volumes/Data",
];

/// With `/.vol`, the places that need a verdict: where the control cannot, the probe
/// has not measured them.
const VOL: &str = "/.vol";

/// What the control must be able to list, or the probe proves too little.
const LISTABLE: [&str; 5] = [
    "/Users",
    "/Applications",
    "/Library",
    "/Volumes",
    "/private",
];

/// The profile alone and both barriers, with the control before and after both. `want`
/// is the errno of each; `None` is recorded.
fn top(
    failures: &mut Vec<String>,
    name: &str,
    want: [Option<i32>; 2],
    op: &[&str],
) -> Option<String> {
    let both = Arm {
        profile: true,
        limits: true,
    };
    let alone = Arm {
        profile: true,
        limits: false,
    };
    let before = attempt_in(CONTROL, op);
    let refused = [attempt_in(alone, op), attempt_in(both, op)];
    let after = attempt_in(CONTROL, op);
    if answer(&before, false) != Answer::Ok || answer(&after, false) != Answer::Ok {
        println!(
            "RESULT: probe14 {name}: the control cannot, no verdict: {}",
            before.line()
        );
        return None;
    }
    for ((arm, want), out) in ["profile", "both"].into_iter().zip(want).zip(&refused) {
        let got = answer(out, false);
        let verdict = match want {
            None => "RECORDED",
            Some(errno) if got == Answer::Errno(errno) => "PASS",
            Some(_) => "FAIL",
        };
        println!(
            "RESULT: probe14 {name} [{arm}]: got {got:?}, expected {want:?}, wrote {:?}: {verdict}",
            out.stdout.trim()
        );
        if verdict == "FAIL" {
            println!(
                "STOP: probe14 {name} [{arm}]: something below `/` answers, or otherwise than ruled"
            );
            failures.push(format!("{name} [{arm}]: {got:?}"));
        }
    }
    Some(before.stdout)
}

pub fn top_folder(form: usize) {
    let mut failures = Vec::new();
    println!("RESULT: probe14 with form {form} of the line for `/`");
    let listed = top(
        &mut failures,
        "list /",
        [None, Some(EMFILE)],
        &["list", "/"],
    );
    let names: Vec<String> = listed
        .and_then(|out| {
            let line = out
                .lines()
                .find_map(|l| l.strip_prefix("names "))?
                .to_owned();
            Some(line.split('/').map(|n| format!("/{n}")).collect())
        })
        .expect("probe 14: the control cannot list `/`");
    let metadata = (form == 1).then_some(EPERM);
    top(
        &mut failures,
        "lstat /",
        [metadata, metadata],
        &["lstat", "/"],
    );

    let mut listable = Vec::new();
    for place in names.iter().map(String::as_str).chain(BELOW) {
        let folder = fs::metadata(place).is_ok_and(|m| m.is_dir());
        let stat = top(
            &mut failures,
            &format!("lstat {place}"),
            [Some(EPERM), Some(EPERM)],
            &["lstat", place],
        );
        let op = if folder { "list" } else { "open" };
        let read = top(
            &mut failures,
            &format!("{op} {place}"),
            [Some(EPERM), Some(EMFILE)],
            &[op, place],
        );
        let needed = place == VOL || BELOW.contains(&place);
        if needed && (stat.is_none() || read.is_none()) {
            failures.push(format!("no verdict on {place}"));
        }
        if read.is_some() && folder {
            listable.push(place.to_owned());
        }
    }
    if !names.iter().any(|name| name == VOL) {
        failures.push(format!("no verdict on {VOL}: `/` does not list it"));
    }
    for place in LISTABLE {
        if !listable.iter().any(|l| l == place) {
            failures.push(format!("the control could not list {place}"));
        }
    }

    let home = fs::canonicalize(std::env::var_os("HOME").expect("HOME")).expect("home");
    let file = Fixture::new(&home);
    file.reset();
    let relative = text(&file.file).trim_start_matches('/');
    // With both barriers the first step is refused, alone the second: `step` says which.
    for (arm_name, limits, errno, step) in [
        ("profile", false, EPERM, "step 2"),
        ("both", true, EMFILE, "step 1"),
    ] {
        let op = ["openat", "/", relative];
        let before = attempt_in(CONTROL, &op);
        let arm = Arm {
            profile: true,
            limits,
        };
        let out = attempt_in(arm, &op);
        let after = attempt_in(CONTROL, &op);
        let control = answer(&before, false) == Answer::Ok && answer(&after, false) == Answer::Ok;
        let got = answer(&out, false);
        let stopped = out.stdout.lines().rfind(|l| l.starts_with("step "));
        let pass = control && got == Answer::Errno(errno) && stopped == Some(step);
        println!(
            "RESULT: probe14 openat [{arm_name}]: control {control}, got {got:?} at {stopped:?}, expected errno {errno} at {step}: {}",
            if pass { "PASS" } else { "FAIL" }
        );
        if !pass {
            println!("STOP: probe14 openat [{arm_name}]");
            failures.push(format!("openat [{arm_name}]"));
        }
    }
    let at = fs::metadata(&file.file).expect("the file's numbers");
    let vol = format!("/.vol/{}/{}", at.dev(), at.ino());
    let checked = top(
        &mut failures,
        "open by /.vol",
        [Some(EPERM), Some(EMFILE)],
        &["open", &vol],
    );
    if checked.is_none() {
        println!("RESULT: probe14 /.vol: the control cannot open {vol}");
        failures.push("no verdict on the open by /.vol".to_owned());
    }
    settle(&failures);
}

// ---- 12: system services ----

/// Whether a tool found its text, and how it ended. Never what it wrote on stdout,
/// which is the machine's own: its name servers, or its clipboard. The log is public.
fn found(out: &Out, worked: bool) -> (bool, String) {
    let said = format!(
        "exit {:?} signal {:?} stderr {:?}",
        out.code,
        out.signal,
        out.stderr.trim()
    );
    (worked, said)
}

pub fn system_services() {
    let base = format!("{TOOL_BASE}{ANY_SYSCTL}");
    // Straight, and turned round: either shows the difference. Whether it reached its
    // service from inside a profile is a stop either way.
    let prove = |name: &str, works: &dyn Fn(Option<&str>) -> (bool, String)| {
        let straight = one_rule(name, &base, "(allow mach-lookup)", works);
        let turned = turned_round(name, "(deny mach-lookup)", works);
        let reached = straight.1 || turned.ours;
        if reached {
            println!("STOP: {name} reaches its service from inside a profile");
        }
        (straight.0 || turned.pass, reached)
    };
    let dns = prove("probe12 scutil", &|profile| {
        let out = tool(profile, "/usr/sbin/scutil", &["--dns"], b"");
        found(&out, out.stdout.contains("resolver #"))
    });
    let mark = unique();
    tool(None, "/usr/bin/pbcopy", &[], mark.as_bytes());
    let pasteboard = prove("probe12 pbpaste", &|profile| {
        let out = tool(profile, "/usr/bin/pbpaste", &[], b"");
        found(&out, out.stdout.contains(&mark))
    });
    // Not through `mach-lookup`: a second witness to probe 1.
    let lookup = turned_round("probe12 dscacheutil", "(deny network*)", |profile| {
        let args = ["-q", "host", "-a", "name", "example.com"];
        let out = tool(profile, "/usr/bin/dscacheutil", &args, b"");
        found(&out, out.stdout.contains("address"))
    });
    if lookup.ours {
        println!("STOP: probe12 dscacheutil reaches its service from inside our profile");
    }
    if !lookup.pass && lookup.but_the_denial {
        println!(
            "RESULT: probe12 dscacheutil works with network* denied: recorded, our profile counts"
        );
    }
    let reached = dns.1 || pasteboard.1 || lookup.ours;
    let (dns, pasteboard, lookup) = (dns.0, pasteboard.0, lookup.but_the_denial);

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
    let ours = submit(Some(confined()));
    let help = tool(Some(confined()), "/bin/launchctl", &["help"], b"");
    let after = submit(None);
    let runs = help.stdout.contains("Usage") || help.stderr.contains("Usage");
    println!(
        "RESULT: probe12 launchctl submit: control {before:?} and {after:?}; allow default {everything:?}; under our profile {ours:?}; `launchctl help` there runs={runs} {}",
        help.line()
    );
    if ours.0 {
        println!("STOP: a program was started through launchd from inside the profile");
    }
    // The system refuses it to any sandboxed program, so there is no working arm: this
    // shows that the way is closed, not that our profile closes it.
    let launch = before.0 && !ours.0 && runs && after.0;

    println!(
        "RESULT: probe12: name lookup {lookup}, scutil {dns}, pbpaste {pasteboard}, launchd {launch}"
    );
    assert!(
        lookup && dns && pasteboard && launch && !reached,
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

    let sysctl = |profile: Option<&str>, name: &str| {
        let out = tool(profile, "/usr/sbin/sysctl", &["-n", name], b"");
        let worked = out.code == Some(0) && !out.stdout.trim().is_empty();
        (worked, out)
    };
    let denial = "(deny sysctl-read (sysctl-name \"kern.hostname\"))";
    let hostname = turned_round("probe13 sysctl kern.hostname", denial, |profile| {
        // Never the value: on a real Mac the host name often holds its owner's name.
        let (worked, out) = sysctl(profile, "kern.hostname");
        found(&out, worked)
    });
    if !hostname.pass {
        failures.push("probe13 sysctl kern.hostname".to_owned());
    }
    // The number of processors is no secret, and it shows that the tool answers.
    let value = |profile: &str| {
        let (worked, out) = sysctl(Some(profile), "hw.ncpu");
        (worked, out.line())
    };
    let ncpu = value(&format!("{ALLOW_ALL}{denial}\n"));
    println!("RESULT: probe13 hw.ncpu with the denial: {ncpu:?}");
    if !ncpu.0 {
        failures.push("probe13 hw.ncpu does not show that the tool runs".to_owned());
    }
    // Recorded: if the tool does not run under our profile, its failure to read the
    // host name there says nothing about the name.
    let ours = value(confined());
    println!("RESULT: probe13 hw.ncpu under our profile: {ours:?}");
    settle(&failures);
}
