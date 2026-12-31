//! Nothing from the vault may reach the output (task #381): it is pasted into a public
//! repository.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use refused_values::{Pair, count, silence_panics};
use serat_core::{NoteParser, ParseError, ParsedNote, RefusalReason, VaultPath};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

const SECRET: &str = "Zyxxq";

fn write(root: &Path, name: &str, bytes: &[u8]) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, bytes).expect("write");
}

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_refused-values"))
        .args(args)
        .env("RUST_BACKTRACE", "full")
        .output()
        .expect("run")
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8(output.stdout.clone()).expect("utf-8"),
        String::from_utf8(output.stderr.clone()).expect("utf-8"),
    )
}

/// The output without its numbers and the padding before them.
fn words(out: &str) -> Vec<String> {
    out.lines()
        .map(|line| {
            line.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ')
                .to_owned()
        })
        .collect()
}

/// One note with each counted thing, every name, key and value holding `SECRET`.
fn hostile_vault() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let s = SECRET;
    let yaml = format!(
        "---\n\
         {s}a: {s} fine\n\
         {s}b: [{s}, {s}]\n\
         {s}c:\n  {s}: 1\n\
         {s}d:\n  - [[{s}]]\n  - {s}\n\
         {s}e: |\n  type: {s}\n  {s}k: {s}\n\
         {s}f: {s}\n  {s} more\n\
         {s}g: \"{s}\n  {s}\"\n\
         {s}h: \"{s}\n\
         {s}i:\n  &{s}\n\
         {s}j:\n  -\n    &{s}\n  -\n    !{s}\n\
         {s}l: [{s}, [{s}]]\n\
         {s} with space: {s}\n\
         {s}.dot: {s}\n\
         \"{s}\": {s}\n\
         {s}/x: {s}\n\
         {s}n:{s}\n\
         ---\n{s} body [[{s}]]\n"
    );
    write(
        dir.path(),
        &format!("{s} folder/{s} note.md"),
        yaml.as_bytes(),
    );
    write(dir.path(), &format!("{s}.pdf"), s.as_bytes());
    write(
        dir.path(),
        &format!("{s} bad.md"),
        b"---\nk: \xff\xfe Zyxxq\n---\n",
    );
    write(
        dir.path(),
        ".obsidian/x.md",
        format!("---\n{s}: |\n---\n").as_bytes(),
    );
    dir
}

#[test]
fn the_binary_prints_the_same_words_for_a_hostile_vault_as_for_an_empty_one() {
    let empty = tempfile::tempdir().expect("tempdir");
    let vault = hostile_vault();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt as _;
        let name = std::ffi::OsString::from_vec(b"Zyxxq \xff.md".to_vec());
        // Not every filesystem takes it.
        let _ = fs::write(vault.path().join(name), b"x");
        let _ = std::os::unix::fs::symlink(SECRET, vault.path().join("Zyxxq link.md"));
    }

    let (plain, plain_err) = text(&run(&[empty.path().as_os_str()]));
    let output = run(&[vault.path().as_os_str()]);
    let (out, err) = text(&output);

    assert!(output.status.success());
    assert_eq!((plain_err.as_str(), err.as_str()), ("", ""));
    assert!(!out.contains(SECRET), "{out}");
    assert_eq!(words(&out), words(&plain));
    assert_ne!(out, plain);
}

#[test]
fn the_counts_of_the_hostile_vault() {
    let vault = hostile_vault();
    let counts = count(
        &Vault::open(vault.path()).expect("open"),
        &CommonMarkParser::new(),
    )
    .expect("count");

    let of = |reason: RefusalReason| counts.reasons[reason as usize];
    let pair = |values, items| Pair { values, items };
    assert_eq!(
        counts.notes,
        counts.read + counts.not_parsed + counts.unreadable
    );
    assert_eq!(counts.read, 1);
    assert_eq!(of(RefusalReason::Nested), pair(1, 1));
    assert_eq!(of(RefusalReason::UnquotedLink), pair(0, 1));
    assert_eq!(of(RefusalReason::BlockText), pair(1, 0));
    assert_eq!(of(RefusalReason::Continued), pair(2, 0));
    assert_eq!(counts.continued_quoted, pair(1, 0));
    assert_eq!(of(RefusalReason::Quote), pair(1, 0));
    assert_eq!(of(RefusalReason::Syntax), pair(1, 2));
    // The map below `c` and the anchor below `i`.
    assert_eq!(counts.values_without_field, 2);
    assert_eq!(counts.lists_lost, 2);
    assert_eq!(counts.lists_lost_to_one_item, 1);
    assert_eq!(counts.lists_read_in_part, 1);
    assert_eq!(
        (counts.keys_space, counts.keys_dot, counts.keys_quoted),
        (1, 1, 1)
    );
    assert_eq!((counts.keys_other, counts.keys_no_space), (1, 1));
    assert_eq!((counts.false_keys, counts.false_types), (2, 1));
    assert_eq!(
        (counts.notes_with_false_key, counts.notes_with_false_type),
        (1, 1)
    );
    // The two items of `b`; `d`, `j` and `l` are lost whole.
    assert_eq!(counts.read_fields.items, 2);
}

#[test]
fn an_online_only_note_is_counted_and_not_read() {
    let vault = hostile_vault();
    let marked = Vault::open(vault.path())
        .expect("open")
        .with_not_local(|path| path.ends_with("note.md"));
    let counts = count(&marked, &CommonMarkParser::new()).expect("count");
    assert_eq!(counts.online_only, 1);
    assert_eq!(counts.read, 0);
    assert_eq!(marked.byte_opens(), 1, "only the other note was opened");
}

#[test]
fn a_wrong_command_line_echoes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), &format!("{SECRET}.md"), b"x");
    let missing = dir.path().join(format!("{SECRET} missing"));
    let file = dir.path().join(format!("{SECRET}.md"));
    for args in [
        vec![],
        vec![missing.as_os_str()],
        vec![file.as_os_str()],
        vec![dir.path().as_os_str(), missing.as_os_str()],
    ] {
        let output = run(&args);
        let (out, err) = text(&output);
        assert!(!output.status.success());
        assert!(!out.contains(SECRET) && !err.contains(SECRET), "{out}{err}");
        assert!(err.lines().count() == 1, "{err}");
    }
}

#[test]
fn a_trailing_quote_from_powershell_is_dropped() {
    let vault = hostile_vault();
    let mut quoted = vault.path().as_os_str().to_owned();
    quoted.push("\"");
    let output = run(&[&quoted]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    assert_eq!(out, text(&run(&[vault.path().as_os_str()])).0);
}

#[cfg(unix)]
#[test]
fn a_named_pipe_is_not_opened() {
    let vault = tempfile::tempdir().expect("tempdir");
    let made = Command::new("mkfifo")
        .arg(vault.path().join("pipe.md"))
        .status()
        .expect("mkfifo");
    assert!(made.success());
    let counts = count(
        &Vault::open(vault.path()).expect("open"),
        &CommonMarkParser::new(),
    )
    .expect("count");
    assert_eq!(counts.read, 0);
    assert_eq!(counts.notes, counts.unreadable);
}

struct Panics;

impl NoteParser for Panics {
    fn parse(&self, path: &VaultPath, bytes: &[u8]) -> Result<ParsedNote, ParseError> {
        panic!("{path:?} {}", String::from_utf8_lossy(bytes));
    }
}

const CHILD: &str = "REFUSED_VALUES_PANIC_VAULT";

/// Run by the test below in a process of its own, so that its stderr can be read.
#[test]
fn panic_in_a_child_process() {
    let Some(root) = std::env::var_os(CHILD) else {
        return;
    };
    silence_panics();
    let counts = count(&Vault::open(root).expect("open"), &Panics).expect("count");
    print!("{counts}");
    assert_eq!((counts.read, counts.not_parsed), (0, counts.notes));
}

#[test]
fn a_panic_while_parsing_prints_nothing_from_the_note() {
    let vault = hostile_vault();
    let output = Command::new(std::env::current_exe().expect("exe"))
        .args(["--exact", "panic_in_a_child_process", "--nocapture"])
        .env(CHILD, vault.path())
        .env("RUST_BACKTRACE", "full")
        .output()
        .expect("run");
    let (out, err) = text(&output);
    assert!(output.status.success(), "{out}{err}");
    assert!(out.contains("could not be parsed"), "{out}");
    assert!(!out.contains(SECRET) && !err.contains(SECRET), "{out}{err}");
}
