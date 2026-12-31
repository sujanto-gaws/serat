//! The D2 export on a synthetic vault with hostile cases (task #367; FR-STR-06,
//! US-11, ADR-0022, C-03; p2-gate-protocol.md §1.1).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use dataview_export::{Publish, check, export, publish, unmap};

/// Every name, path and private string below is invented and must not reach a copy.
const SECRETS: &[&str] = &[
    "Acme",
    "acme",
    "ACME",
    "Meet",
    "meet",
    "Zürich",
    "ü",
    "O'Brien",
    "Payroll",
    "Secret",
    "Client X",
    "Bluebird",
    "kraken",
    "Clients",
    "Vertrag",
    "rumour",
    "Heron",
    "Q3 goals",
    "2026-01-05",
    "Daily",
    "salary-talk",
    "Дневник",
    "Gone Project",
    "blk-9",
];

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write");
}

const HOSTILE: &str = "---\r\naliases: [Bluebird]\r\n---\r\n\
```dataview\r\n\
TABLE status AS \"Client X\", file.name FROM \"Clients/Acme\" AND #kraken/salary-talk\r\n\
// rumour: Acme is in trouble\r\n\
WHERE status = \"Client X\" AND contains(file.name, \"Meet\") AND file.name != \"meet\"\r\n\
  AND file.folder = \"Clients/Acme\" AND date(due) < date(today) + dur(3 days)\r\n\
SORT file.name ASC\r\n\
```\r\n\
\r\n\
> [!info] callout\r\n\
> ~~~dataview\r\n\
> LIST FROM [[Meeting Acme#Q3 goals|Heron]] OR \"Clients/Acme/Vertrag Zürich\"\r\n\
> ~~~\r\n\
\r\n\
- item\r\n\
\r\n\
  ```dataview\r\n\
  TASK WHERE contains(text, \"O'Brien\") AND x = [[Дневник#^blk-9]] OR y = [[Gone Project]] AND meta(section).subpath = \"Secret\"\r\n\
  ```\r\n\
\r\n\
Total `= this.Ledger + \" Payroll\"` and `$= dv.pages('\"Secret\"')` here.\r\n\
\r\n\
````markdown\r\n\
```dataview\r\n\
LIST FROM \"Secret\"\r\n\
```\r\n\
`= this.Secret`\r\n\
````\r\n\
\r\n\
```dataviewjs\r\n\
dv.list(\"Acme\")\r\n\
```\r\n";

struct Setup {
    _dir: tempfile::TempDir,
    vault: PathBuf,
    out: PathBuf,
    repo: PathBuf,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = dir.path().join("vault");
    put(&vault, "Home.md", HOSTILE);
    put(&vault, "Clients/Acme/Vertrag Zürich.md", "x");
    put(&vault, "Clients/Meeting Acme.md", "## Q3 goals\n");
    put(&vault, "Clients/meet.md", "#kraken/salary-talk\n");
    put(
        &vault,
        "Daily/2026-01-05.md",
        "```dataview\nLIST WHERE file.name = \"2026-01-05\" OR file.name = \"ACME\" OR x = \"acme\"\n```\n",
    );
    // Note names equal to a field name and to a keyword.
    put(&vault, "status.md", "x");
    put(&vault, "from.md", "x");
    put(&vault, "O'Brien.md", "x");
    let out = dir.path().join("out");
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join("bench/compat")).expect("repo");
    fs::create_dir_all(repo.join(".git")).expect("git");
    Setup {
        _dir: dir,
        vault,
        out,
        repo,
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.insert(path.clone(), fs::read(path).expect("read"));
            }
        }
    }
    files
}

fn text(path: PathBuf) -> String {
    fs::read_to_string(path).expect("read")
}

fn quoted(query: &str) -> Vec<&str> {
    query.split('"').skip(1).step_by(2).collect()
}

/// Spaces, punctuation and upper case stand where they stood, and non-ASCII
/// stays non-ASCII but is another character.
fn assert_mirrors(original: &str, placeholder: &str) {
    assert_eq!(original.chars().count(), placeholder.chars().count());
    for (a, b) in original.chars().zip(placeholder.chars()) {
        if a.is_alphanumeric() {
            assert_ne!(a, b, "{original} -> {placeholder}");
            assert_eq!(a.is_ascii(), b.is_ascii(), "{original} -> {placeholder}");
            assert_eq!(a.is_uppercase(), b.is_uppercase());
        } else {
            assert_eq!(a, b, "{original} -> {placeholder}");
        }
    }
}

#[test]
fn counts_the_population_and_leaves_the_vault_alone() {
    let s = setup();
    let before = snapshot(&s.vault);
    let summary = export(&s.vault, &s.out).expect("export");
    assert_eq!((summary.blocks, summary.inline), (4, 1));
    assert_eq!((summary.js_blocks, summary.js_inline), (1, 1));
    assert_eq!(summary.proved, 5);
    // The fence quoted inside another fence is in the text search only.
    assert_eq!(summary.raw_fences, 5);
    assert_eq!(before, snapshot(&s.vault));
}

#[test]
fn no_copy_holds_a_name_or_a_private_string_and_the_shape_stays() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let copies: String = snapshot(&s.out.join("copies"))
        .values()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect();
    for secret in SECRETS {
        assert!(!copies.contains(secret), "{secret} in:\n{copies}");
    }
    // Daily/2026-01-05.md sorts before Home.md.
    let daily = text(s.out.join("copies/q001.dql"));
    assert!(daily.starts_with("LIST WHERE file.name = \"19"), "{daily}");
    let (upper, lower) = (quoted(&daily)[1], quoted(&daily)[2]);
    assert_ne!(upper, lower);
    assert_eq!(upper.to_lowercase(), lower);

    let table = text(s.out.join("copies/q002.dql"));
    assert!(table.contains("\n// comment "), "{table}");
    assert!(table.contains("date(due) < date(today) + dur(3 days)\nSORT file.name ASC"));
    let strings = quoted(&table);
    assert_mirrors("Client X", strings[0]);
    // One original, one placeholder; a folder source keeps two segments.
    assert_eq!(strings[0], strings[2], "{table}");
    assert_mirrors("Clients/Acme", strings[1]);
    assert_eq!(strings[1], strings[5]);
    assert_mirrors("Meet", strings[3]);
    assert_eq!(strings[3].to_lowercase(), strings[4]);

    // A contained name stays contained: "Meet" in "Meeting Acme".
    let list = text(s.out.join("copies/q003.dql"));
    let target = &list[list.find("[[").expect("link") + 2..list.find('#').expect("#")];
    assert_mirrors("Meeting Acme", target);
    assert!(target.starts_with(strings[3]), "{target} / {}", strings[3]);
    assert_mirrors("Clients/Acme/Vertrag Zürich", quoted(&list)[0]);

    let task = text(s.out.join("copies/q004.dql"));
    assert_mirrors("O'Brien", quoted(&task)[0]);

    let manifest = text(s.out.join("copies/manifest.tsv"));
    assert!(manifest.contains("q002\tblock\tfolder\tno"), "{manifest}");
    assert!(manifest.contains("\tfile\tno"), "{manifest}");
    assert!(manifest.contains("inline\t-\tyes"), "{manifest}");
    assert!(manifest.contains("dataviewjs\t-\t-\t-"), "{manifest}");
    assert!(!s.out.join("copies/q007.dql").exists());
}

#[test]
fn publish_stops_on_hits_then_on_the_review_and_only_then_copies() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let target = s.repo.join("bench/compat/dataview");
    let Publish::Hits(hits) = publish(&s.out, &s.repo, None).expect("publish") else {
        panic!("the field `status` and the keyword `from` are note names");
    };
    let names: BTreeSet<&str> = hits.iter().map(|h| h.name.as_str()).collect();
    assert!(
        names.contains("status") && names.contains("from"),
        "{names:?}"
    );
    assert!(!target.exists());

    let keep: String = names.iter().map(|n| format!("keep {n}\n")).collect();
    fs::write(s.out.join("judgements.txt"), keep).expect("judge");
    let Publish::Review { review, code } = publish(&s.out, &s.repo, None).expect("publish") else {
        panic!("the review comes before any copy");
    };
    assert!(review.contains("word\tstatus"), "{review}");
    assert!(review.contains("word\tLedger"), "{review}");
    assert!(!target.exists());
    assert!(matches!(
        publish(&s.out, &s.repo, Some("00000000")),
        Ok(Publish::Review { .. })
    ));
    assert!(matches!(
        publish(&s.out, &s.repo, Some(&code)),
        Ok(Publish::Done(7))
    ));
    assert!(target.join("q001.dql").is_file());
}

#[test]
fn the_check_finds_fragments_headings_dead_links_and_either_normalisation() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    // A commit message: a fragment, a heading, a block reference, a link to a
    // note that never existed, and a name typed with a combining mark.
    let message = s.out.join("message.txt");
    fs::write(
        &message,
        "MEET; q3 goals; blk-9; gone project; Vertrag Zu\u{308}rich; q003 is fine",
    )
    .expect("write");
    let hits = check(&s.out, &message).expect("check");
    let names: BTreeSet<&str> = hits.iter().map(|h| h.name.as_str()).collect();
    for expected in [
        "meet",
        "q3 goals",
        "blk-9",
        "gone project",
        "vertrag zürich",
    ] {
        assert!(names.contains(expected), "{expected}: {names:?}");
    }
}

#[test]
fn a_hidden_word_is_replaced_and_a_rerun_keeps_numbers_and_placeholders() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let before = text(s.out.join("copies/q002.dql"));
    fs::write(s.out.join("judgements.txt"), "hide status\n").expect("judge");
    put(&s.vault, "A.md", "`= this.status`\n");
    let summary = export(&s.vault, &s.out).expect("again");
    assert_eq!(summary.proved, 6);
    let after = text(s.out.join("copies/q002.dql"));
    assert!(!after.contains("status"), "{after}");
    assert_eq!(quoted(&before), quoted(&after));
    // The new query has a new number; the old ones keep theirs.
    assert!(text(s.out.join("copies/manifest.tsv")).contains("q008\tinline"));

    let sq = s.out.join("q.sq");
    let folder = quoted(&after)[1];
    fs::write(&sq, format!("from folder:\"{folder}\"")).expect("sq");
    assert_eq!(
        unmap(&s.out, &sq).expect("unmap"),
        "from folder:\"Clients/Acme\""
    );
}

#[test]
fn an_edited_copy_is_not_published() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    fs::write(s.out.join("copies/q001.dql"), "LIST").expect("edit");
    assert!(publish(&s.out, &s.repo, None).is_err());
}

#[test]
fn an_output_folder_in_the_vault_or_a_work_tree_is_refused() {
    let s = setup();
    for bad in [s.vault.join("out"), s.repo.join("a/b"), s.vault.clone()] {
        assert!(export(&s.vault, &bad).is_err(), "{}", bad.display());
    }
    assert!(!s.vault.join("out").exists());
    assert!(!s.repo.join("a").exists());
}

#[test]
fn the_inline_prefixes_come_from_dataviews_settings() {
    let s = setup();
    put(
        &s.vault,
        ".obsidian/plugins/dataview/data.json",
        r#"{"inlineQueryPrefix":"q:","inlineJsQueryPrefix":"js:"}"#,
    );
    put(
        &s.vault,
        "P.md",
        "`q: this.file.name` `js: 1` `= not one now`\n",
    );
    let summary = export(&s.vault, &s.out).expect("export");
    assert_eq!((summary.inline, summary.js_inline), (1, 1));
}

#[test]
fn the_tool_has_no_way_to_reach_the_network() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (path, bytes) in snapshot(&src) {
        let code = String::from_utf8_lossy(&bytes).into_owned();
        for word in ["std::net", "process::Command", "TcpStream"] {
            assert!(!code.contains(word), "{word} in {}", path.display());
        }
    }
}
