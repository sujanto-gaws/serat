//! The D2 export on a synthetic vault with hostile cases (task #367; FR-STR-06,
//! US-11, ADR-0022, C-03; p2-gate-protocol.md §1.1).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use dataview_export::{Checked, Publish, check, export, publish, unmap};

/// Every name, path and private string below is invented and must not reach a copy.
const SECRETS: &[&str] = &[
    "Acme",
    "Meet",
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
    dir: tempfile::TempDir,
    vault: PathBuf,
    out: PathBuf,
    repo: PathBuf,
}

/// An empty vault, a repository and a place for the private folder.
fn bare() -> Setup {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = dir.path().join("vault");
    fs::create_dir_all(vault.join(".obsidian")).expect("vault");
    let out = dir.path().join("out");
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join("bench/compat")).expect("repo");
    fs::create_dir_all(repo.join(".git")).expect("git");
    Setup {
        dir,
        vault,
        out,
        repo,
    }
}

fn setup() -> Setup {
    let s = bare();
    put(&s.vault, "Home.md", HOSTILE);
    put(&s.vault, "Clients/Acme/Vertrag Zürich.md", "x");
    put(&s.vault, "Clients/Meeting Acme.md", "## Q3 goals\n");
    put(&s.vault, "Clients/meet.md", "#kraken/salary-talk\n");
    put(
        &s.vault,
        "Daily/2026-01-05.md",
        "```dataview\nLIST WHERE file.name = \"2026-01-05\" OR file.name = \"ACME\" OR x = \"acme\"\n```\n",
    );
    // Note names equal to a field name and to a keyword.
    put(&s.vault, "status.md", "x");
    put(&s.vault, "from.md", "x");
    put(&s.vault, "O'Brien.md", "x");
    s
}

/// One block query in a vault with the given other notes.
fn one(query: &str, notes: &[&str]) -> Setup {
    let s = bare();
    put(&s.vault, "Q.md", &format!("```dataview\n{query}\n```\n"));
    for note in notes {
        put(&s.vault, &format!("{note}.md"), "x");
    }
    s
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

fn copy(s: &Setup, number: u32) -> String {
    text(s.out.join(format!("copies/q{number:03}.dql")))
}

/// The file name of one copy. Numbers are random, and a `dataviewjs` entry has one
/// and no file.
fn some_copy(folder: &Path) -> PathBuf {
    snapshot(folder)
        .into_keys()
        .find(|p| p.extension().is_some_and(|e| e == "dql"))
        .expect("a copy")
}

/// The copy of the query that holds `marker`, a text that stays in clear.
fn copy_with(s: &Setup, marker: &str) -> String {
    snapshot(&s.out.join("copies"))
        .into_iter()
        .filter(|(p, _)| p.extension().is_some_and(|e| e == "dql"))
        .map(|(_, b)| String::from_utf8(b).expect("utf-8"))
        .find(|c| c.contains(marker))
        .expect(marker)
}

fn quoted(query: &str) -> Vec<&str> {
    query.split('"').skip(1).step_by(2).collect()
}

fn judge(s: &Setup, lines: &str) {
    fs::write(s.out.join("judgements.txt"), lines).expect("judge");
}

fn names(checked: &Checked) -> BTreeSet<&str> {
    checked.hits.iter().map(|h| h.name.as_str()).collect()
}

/// The names the check finds in `content`, saved to a file.
fn found(s: &Setup, content: &[u8]) -> BTreeSet<String> {
    let file = s.dir.path().join("message.txt");
    fs::write(&file, content).expect("write");
    let checked = check(&s.out, &file).expect("check");
    checked.hits.into_iter().map(|h| h.name).collect()
}

/// Keeps every hit, then returns the review and its code.
fn review(s: &Setup) -> (String, String) {
    if let Publish::Hits(checked) = publish(&s.out, &s.repo, None).expect("publish") {
        let mut lines = text(s.out.join("judgements.txt"));
        for name in names(&checked) {
            lines.push_str(&format!("keep {name}\n"));
        }
        judge(s, &lines);
    }
    match publish(&s.out, &s.repo, None).expect("publish") {
        Publish::Review { review, code, .. } => (review, code),
        other => panic!("{other:?}"),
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
    assert_eq!(summary.raw_inline, 2);
    assert_eq!(before, snapshot(&s.vault));
}

#[test]
fn no_copy_holds_a_name_or_a_private_string_and_the_shape_stays() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let copies: String = snapshot(&s.out.join("copies"))
        .values()
        .map(|b| String::from_utf8_lossy(b).to_lowercase())
        .collect();
    for secret in SECRETS {
        assert!(
            !copies.contains(&secret.to_lowercase()),
            "{secret} in:\n{copies}"
        );
    }
    let daily = copy_with(&s, "x = \"");
    let date = quoted(&daily)[0];
    assert!(date.starts_with("19") && date.len() == 10, "{daily}");
    let (upper, lower) = (quoted(&daily)[1], quoted(&daily)[2]);
    assert_ne!(upper, lower);
    assert_eq!(upper.to_lowercase(), lower.to_lowercase());

    let table = copy_with(&s, "TABLE");
    assert!(table.contains("\n// comment "), "{table}");
    assert!(table.contains("date(due) < date(today) + dur(3 days)\nSORT file.name ASC"));
    let strings = quoted(&table);
    // One original, one placeholder; a folder source keeps two segments.
    assert_eq!(strings[0], strings[2], "{table}");
    assert!(!strings[0].contains(' '), "no space is kept: {table}");
    assert_eq!(strings[1], strings[5]);
    assert_eq!(strings[1].split('/').count(), 2);
    assert_eq!(strings[3].to_lowercase(), strings[4].to_lowercase());

    // "Meet" stands only inside the word "Meeting": the copy does not show it.
    let list = copy_with(&s, "LIST FROM [[");
    let target = &list[list.find("[[").expect("link") + 2..list.find('#').expect("#")];
    assert!(
        !target.to_lowercase().contains(&strings[3].to_lowercase()),
        "{target} / {}",
        strings[3]
    );
    let path = quoted(&list)[0];
    assert_eq!(path.split('/').count(), 3);
    assert!(
        path.starts_with(strings[1]),
        "the folder is the same: {list}"
    );
    assert!(!path.contains('é'), "nothing searches for it: {list}");
    assert!(!quoted(&copy_with(&s, "TASK"))[0].contains(['\'', '’']));

    let manifest = text(s.out.join("copies/manifest.tsv"));
    for row in [
        "block\tfolder\tno\tyes\tyes",
        "\tfile\tno\tno\tno",
        "inline\t-\tyes\tno\tno",
        "dataviewjs\t-\t-\t-\t-\t-",
    ] {
        assert!(manifest.contains(row), "{row}: {manifest}");
    }
}

/// The reviewer's attack on #367 at 6c89918: placeholders from a fixed seed, taken
/// in order of length and spelling, gave back letters and order.
#[test]
fn placeholders_say_nothing_about_letters_length_or_order() {
    const SURNAMES: &[&str] = &[
        "Abel", "Baker", "Carlsson", "Dietrich", "Eriksen", "Fischer", "Garcia", "Haugen",
        "Ivanov", "Jensen", "Kowalski", "Larsen", "Moreau", "Novak", "Olsen", "Petrov", "Quist",
        "Rossi", "Schmidt", "Tanaka", "Ueda", "Vogel", "Weber", "Xu", "Yilmaz", "Zhang", "Berg",
        "Dahl", "Holm", "Lund",
    ];
    let list: Vec<String> = SURNAMES.iter().map(|n| format!("\"{n}\"")).collect();
    let query = format!("LIST FROM {}", list.join(" OR "));
    let numbers = || -> Vec<u32> {
        let s = one(&query, SURNAMES);
        export(&s.vault, &s.out).expect("export");
        quoted(&copy(&s, 1))
            .iter()
            .map(|p| {
                let digits = p.strip_prefix("Name").expect("neutral name");
                assert_eq!(digits.len(), 4, "no length of the original: {p}");
                digits.parse().expect("number")
            })
            .collect()
    };
    let (a, b) = (numbers(), numbers());
    let mut sorted = a.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (1..=30).collect::<Vec<_>>());
    // Two runs on the same vault agree by chance once in 30! times.
    assert_ne!(a, b);
}

#[test]
fn publish_stops_on_hits_then_on_the_review_and_only_then_copies() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let target = s.repo.join("bench/compat/dataview");
    let Publish::Hits(hits) = publish(&s.out, &s.repo, None).expect("publish") else {
        panic!("the field `status` and the keyword `from` are note names");
    };
    assert!(
        names(&hits).contains("status") && names(&hits).contains("from"),
        "{hits:?}"
    );
    assert!(!target.exists());

    let (review, code) = review(&s);
    assert!(review.contains("word\tstatus"), "{review}");
    assert!(review.contains("word\tLedger"), "{review}");
    assert!(
        review.contains("file extensions, an inline prefix"),
        "{review}"
    );
    assert!(!target.exists());
    assert!(matches!(
        publish(&s.out, &s.repo, Some("00000000")),
        Ok(Publish::Review { .. })
    ));
    assert!(matches!(
        publish(&s.out, &s.repo, Some(&code)),
        Ok(Publish::Done(7))
    ));
    assert!(some_copy(&target).is_file());
}

#[test]
fn the_review_shows_strings_and_numbers_and_flags_vault_words() {
    let s = one(
        "TABLE gross_salary FROM \"a\" WHERE n > 4200 AND due > date(\"2027-02\") AND file.ext = \"md\"",
        &["Salary review"],
    );
    export(&s.vault, &s.out).expect("export");
    let (review, _) = review(&s);
    for line in ["number or date\t4200", "string\t2027-02", "string\tmd"] {
        assert!(review.contains(line), "{line}: {review}");
    }
    assert!(
        review.contains("word\tgross_salary\tq001\tSHARES A WORD WITH A VAULT NAME"),
        "{review}"
    );
    assert!(copy(&s, 1).contains("file.ext = \"md\""));
}

#[test]
fn the_check_finds_fragments_headings_dead_links_and_either_normalisation() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let hits = found(
        &s,
        "MEET; q3 goals; blk-9; gone project; Vertrag Zu\u{308}rich; q003 is fine".as_bytes(),
    );
    for expected in [
        "meet",
        "q3 goals",
        "blk-9",
        "gone project",
        "vertrag zurich",
    ] {
        assert!(hits.contains(expected), "{expected}: {hits:?}");
    }
}

#[test]
fn the_check_reads_what_windows_writes_and_refuses_what_it_cannot_read() {
    let s = one("LIST", &["Anna Karlsson", "AcmeCorp Plan"]);
    export(&s.vault, &s.out).expect("export");
    let message = "see Anna Karlsson";
    let le: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain(message.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let be: Vec<u8> = [0xfe, 0xff]
        .into_iter()
        .chain(message.encode_utf16().flat_map(u16::to_be_bytes))
        .collect();
    for bytes in [&le, &be] {
        assert!(found(&s, bytes).contains("anna karlsson"));
    }
    // Broken by a new line, a no-break space, a zero-width character.
    for broken in [
        "Anna\r\nKarlsson",
        "Anna\u{a0}Karlsson",
        "Anna Karl\u{200b}sson",
    ] {
        assert!(
            found(&s, broken.as_bytes()).contains("anna karlsson"),
            "{broken:?}"
        );
    }
    // One word of a name, and a name inside a longer word.
    assert!(found(&s, b"ask Karlsson").contains("karlsson"));
    assert!(found(&s, b"xacmex").contains("acme"));
    // A note added after the export.
    put(&s.vault, "Project Falcon.md", "x");
    assert!(found(&s, b"falcon is late").contains("falcon"));
    // cp1252, and UTF-16 without a mark.
    let file = s.dir.path().join("message.txt");
    for bytes in [&b"Z\xfcrich"[..], &le[2..]] {
        fs::write(&file, bytes).expect("write");
        assert!(check(&s.out, &file).is_err());
    }
    // The vault gone: the old names are used, and it says so.
    fs::remove_dir_all(&s.vault).expect("remove");
    fs::write(&file, "karlsson").expect("write");
    let checked = check(&s.out, &file).expect("check");
    assert!(checked.warning.is_some() && names(&checked).contains("karlsson"));
}

#[test]
fn aliases_and_body_tags_are_names() {
    let s = one("LIST", &[]);
    put(
        &s.vault,
        "N.md",
        "---\naliases:\n  - Zephyrine\n---\nSee #quetzal/obsidianite\n",
    );
    export(&s.vault, &s.out).expect("export");
    let hits = found(&s, b"zephyrine quetzal obsidianite");
    assert_eq!(hits.len(), 3, "{hits:?}");
}

#[test]
fn a_hidden_word_is_replaced_and_a_rerun_keeps_numbers_and_placeholders() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let before = copy_with(&s, "TABLE");
    let rows = |s: &Setup| text(s.out.join("copies/manifest.tsv"));
    let old_rows = rows(&s);
    judge(&s, "hide status\n");
    put(&s.vault, "A.md", "`= this.status`\n");
    let summary = export(&s.vault, &s.out).expect("again");
    assert_eq!(summary.proved, 6);
    let after = copy_with(&s, "TABLE");
    assert!(!after.contains("status"), "{after}");
    assert_eq!(quoted(&before), quoted(&after));
    // The new query has a new number; the old ones keep theirs.
    let new_rows = rows(&s);
    assert!(new_rows.contains("q008\tinline"), "{new_rows}");
    for row in old_rows.lines() {
        assert!(new_rows.contains(row), "{row}: {new_rows}");
    }

    let sq = s.dir.path().join("q.sq");
    let folder = quoted(&after)[1];
    fs::write(&sq, format!("from folder:\"{folder}\"")).expect("sq");
    assert_eq!(
        unmap(&s.out, &sq).expect("unmap"),
        "from folder:\"Clients/Acme\""
    );
}

#[test]
fn a_hide_that_matches_nothing_is_refused() {
    let s = one("LIST WHERE gross_salary > 1", &[]);
    export(&s.vault, &s.out).expect("export");
    for bad in ["hide salary\n", "hide WHERE\n"] {
        judge(&s, bad);
        assert!(export(&s.vault, &s.out).is_err(), "{bad}");
    }
    judge(&s, "hide gross_salary\n");
    export(&s.vault, &s.out).expect("whole word");
    assert!(!copy(&s, 1).contains("gross_salary"));
}

#[test]
fn a_fence_that_never_closes_stops_the_export() {
    for body in [
        "```dataview\nLIST\n\nprivate prose\n",
        "```dataview\nLIST\n\nprose\n```js\nx\n```\n",
        "> ```dataview\n> LIST\n\nprose\n",
        "```\nexample\n\n```dataview\nLIST\n",
    ] {
        let s = bare();
        put(&s.vault, "N.md", body);
        assert!(export(&s.vault, &s.out).is_err(), "{body}");
        assert!(!s.out.join("copies").exists(), "{body}");
    }
}

#[test]
fn a_string_over_two_lines_and_an_unterminated_string_hide_everything() {
    for query in [
        "LIST WHERE x = \"first\n// Zebediah\nQuillon\"",
        "LIST WHERE x = \"never closed Quillon Zebediah",
        "LIST\n// comment with \" Zebediah\nWHERE x = \"Quillon\"",
    ] {
        let s = one(query, &[]);
        export(&s.vault, &s.out).expect("export");
        let copy = copy(&s, 1);
        assert!(!copy.contains("Zebediah"), "{copy}");
        assert!(!copy.contains("Quillon"), "{copy}");
    }
}

#[test]
fn a_pattern_keeps_its_operators_and_no_letter_of_a_name() {
    let s = one(
        r#"LIST WHERE regextest("^\\d{4}-[a-z]+ (?i)data-zone a-zora {Acme} \\\\Bruno [Carl]$", x)"#,
        &[],
    );
    export(&s.vault, &s.out).expect("export");
    let copy = copy(&s, 1);
    for kept in [r"^\\d{4}-[a-z]+ (?i)", r"\\\\Name", "]$"] {
        assert!(copy.contains(kept), "{kept}: {copy}");
    }
    for secret in ["data", "zone", "Acme", "Bruno", "runo", "Carl"] {
        assert!(!copy.contains(secret), "{secret}: {copy}");
    }
    assert_eq!(copy.matches("a-z").count(), 1, "only in the class: {copy}");
    let (review, _) = review(&s);
    assert!(review.contains("may no longer match"), "{review}");
}

#[test]
fn symbol_names_are_replaced_and_lost_order_is_asked_about() {
    let s = one(
        "LIST FROM \"📥/sub\" WHERE contains(text, \"✅\") AND d > date(\"2026-01-01\") AND d < date(\"2026-02-01\") AND İstanbul = Istanbul",
        &["2026-01-01", "📥/note"],
    );
    export(&s.vault, &s.out).expect("export");
    let query = copy(&s, 1);
    assert!(
        !query.contains('📥') && !query.contains("2026-01-01"),
        "{query}"
    );
    assert!(
        query.contains('✅') && query.contains("2026-02-01"),
        "{query}"
    );
    let (review, _) = review(&s);
    assert!(review.contains("their order is lost"), "{review}");
}

#[test]
fn a_readable_word_that_looks_like_a_placeholder_is_asked_about() {
    let s = one("LIST FROM \"Secret\"", &[]);
    export(&s.vault, &s.out).expect("export");
    let placeholder = quoted(&copy(&s, 1))[0].to_owned();
    put(
        &s.vault,
        "Z.md",
        &format!("```dataview\nLIST WHERE {placeholder}\n```\n"),
    );
    let summary = export(&s.vault, &s.out).expect("again");
    assert_eq!(summary.proved, 2);
    let (review, _) = review(&s);
    assert!(review.contains("looks like a placeholder"), "{review}");
}

#[test]
fn what_changed_after_the_export_is_not_published() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let (_, code) = review(&s);
    let copies = s.out.join("copies");
    // An edited copy, then a file of the owner's own among them.
    let edited = some_copy(&copies);
    let original = text(edited.clone());
    fs::write(&edited, "LIST").expect("edit");
    assert!(publish(&s.out, &s.repo, Some(&code)).is_err());
    fs::write(&edited, original).expect("restore");
    fs::write(copies.join("notes.txt"), "mine").expect("extra");
    assert!(publish(&s.out, &s.repo, Some(&code)).is_err());
    fs::remove_file(copies.join("notes.txt")).expect("remove");
    // An edited review.txt changes nothing: the review comes from the map.
    fs::write(s.out.join("review.txt"), "nothing to see").expect("edit");
    let (again, same) = review(&s);
    assert!(again.contains("Ledger") && same == code);
    // A hide added without a new export.
    let kept = text(s.out.join("judgements.txt"));
    judge(&s, &format!("{kept}hide Ledger\n"));
    assert!(publish(&s.out, &s.repo, Some(&code)).is_err());
    assert!(!s.repo.join("bench/compat/dataview").exists());
}

#[test]
fn a_copy_that_does_not_give_back_its_original_is_not_published() {
    let s = one("LIST FROM \"Secret\"", &[]);
    export(&s.vault, &s.out).expect("export");
    let map = s.out.join("private/map.json");
    let placeholder = quoted(&copy(&s, 1))[0].to_owned();
    // A map that no longer fits its own copies.
    let json = text(map.clone());
    let damaged = json.replacen(
        &format!("\"Secret\": \"{placeholder}\""),
        "\"Secret\": \"Name9999\"",
        1,
    );
    assert_ne!(json, damaged);
    fs::write(map, damaged).expect("damage");
    assert!(publish(&s.out, &s.repo, None).is_err());
}

#[test]
fn a_query_that_is_gone_is_not_left_published_in_silence() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let (_, code) = review(&s);
    publish(&s.out, &s.repo, Some(&code)).expect("publish");
    let target = s.repo.join("bench/compat/dataview");
    let daily = snapshot(&target)
        .keys()
        .filter(|p| text((*p).clone()).contains("x = \""))
        .map(|p| p.file_name().expect("name").to_string_lossy().into_owned())
        .next()
        .expect("the daily query");
    let sq = daily.replace("dql", "sq");
    fs::write(target.join(&sq), "from tag:x").expect("sq");
    fs::remove_file(s.vault.join("Daily/2026-01-05.md")).expect("delete");
    export(&s.vault, &s.out).expect("again");
    let Publish::Retired(mut files) = publish(&s.out, &s.repo, None).expect("publish") else {
        panic!("the old copy and its SQ file are still there");
    };
    files.sort();
    assert_eq!(files, [daily, sq]);
}

#[test]
fn the_private_folder_stays_out_of_vaults_and_work_trees_for_every_command() {
    let s = setup();
    let other = s.dir.path().join("other");
    fs::create_dir_all(other.join(".obsidian")).expect("other vault");
    for bad in [
        s.vault.join("out"),
        s.repo.join("a/b"),
        other.join("out"),
        s.vault.clone(),
        s.dir.path().to_owned(),
    ] {
        assert!(export(&s.vault, &bad).is_err(), "{}", bad.display());
    }
    assert!(!s.vault.join("out").exists() && !s.repo.join("a").exists());
    assert!(export(&s.vault.join("Clients"), &s.out).is_err());

    // A good folder that has since been moved into a vault.
    export(&s.vault, &s.out).expect("export");
    fs::create_dir_all(s.out.join(".obsidian")).expect("moved");
    let file = s.dir.path().join("q.sq");
    fs::write(&file, "x").expect("sq");
    assert!(publish(&s.out, &s.repo, None).is_err());
    assert!(check(&s.out, &file).is_err());
    assert!(unmap(&s.out, &file).is_err());
}

#[test]
fn a_folder_that_is_not_an_obsidian_vault_keeps_the_private_folder_out_too() {
    let s = one("LIST", &[]);
    fs::remove_dir(s.vault.join(".obsidian")).expect("plain folder");
    assert!(export(&s.vault, &s.vault.join("out")).is_err());
    assert!(!s.vault.join("out").exists());
    // Nor by a link in the vault that leads out of it.
    #[cfg(unix)]
    {
        fs::create_dir_all(&s.out).expect("out");
        std::os::unix::fs::symlink(&s.out, s.vault.join("out-link")).expect("link");
        assert!(export(&s.vault, &s.vault.join("out-link")).is_err());
        fs::remove_file(s.vault.join("out-link")).expect("unlink");
    }
    // Nor around it: an earlier export folder that the vault was moved into.
    export(&s.vault, &s.out).expect("export");
    fs::rename(&s.vault, s.out.join("vault")).expect("move");
    assert!(export(&s.out.join("vault"), &s.out).is_err());
}

/// Containment is kept only between a searched text and the text that holds it
/// as whole words.
#[test]
fn a_searched_text_shows_only_where_it_stands_as_whole_words() {
    let s = one(
        "LIST FROM \"Acme Corp\" OR \"Acmex\" WHERE contains(file.name, \"Acme\") AND y = \"Corp\"",
        &[],
    );
    export(&s.vault, &s.out).expect("export");
    let query = copy(&s, 1);
    let strings = quoted(&query);
    let (corp, acmex, searched, value) = (strings[0], strings[1], strings[2], strings[3]);
    assert!(corp.starts_with(&format!("{searched}-")), "{query}");
    assert!(!acmex.contains(searched), "{query}");
    // Nothing searches for "Corp", so it shows nowhere.
    assert!(!corp.contains(value), "{query}");
    assert!(text(s.out.join("copies/manifest.tsv")).contains("\tyes\t-"));
    let (review, _) = review(&s);
    assert!(review.contains("inside a word"), "{review}");

    // The text searched in is not the text searched for.
    let s = one(
        "LIST FROM \"Acme Plan Two\" WHERE contains(\"Acme Plan\", x)",
        &[],
    );
    export(&s.vault, &s.out).expect("export");
    let query = copy(&s, 1);
    let strings = quoted(&query);
    assert!(!strings[0].contains(strings[1]), "{query}");

    let s = one(
        "LIST FROM \"Acme Corp\" WHERE contains(file.name, \"Acme\")",
        &[],
    );
    export(&s.vault, &s.out).expect("export");
    assert!(text(s.out.join("copies/manifest.tsv")).contains("\tno\t-"));
}

#[test]
fn containment_needs_both_texts_in_one_query_and_is_listed() {
    let s = bare();
    put(
        &s.vault,
        "Q.md",
        "```dataview\nLIST WHERE contains(file.name, \"Acme\")\n```\n\n\
         ```dataview\nLIST FROM \"Acme Corp\"\n```\n",
    );
    export(&s.vault, &s.out).expect("export");
    let part = quoted(&copy_with(&s, "contains"))[0].to_owned();
    let whole = quoted(&copy_with(&s, "FROM"))[0].to_owned();
    assert!(!whole.contains(&part), "{whole} / {part}");
    let (seen, _) = review(&s);
    assert!(!seen.contains("\tin\t"), "{seen}");

    let s = one(
        "LIST FROM \"Acme Corp\" WHERE contains(file.name, \"Acme\")",
        &[],
    );
    export(&s.vault, &s.out).expect("export");
    let query = copy(&s, 1);
    let strings = quoted(&query);
    let (seen, _) = review(&s);
    let line = format!("{}\tin\t{}\tq001", strings[1], strings[0]);
    assert!(seen.contains(&line), "{line}: {seen}");
}

#[test]
fn a_comma_in_a_list_does_not_move_the_searched_argument() {
    let s = one(
        "LIST FROM \"Acme Corp\" WHERE contains([\"x\", \"Acme\"], y) AND contains({a: 1, b: \"Corp\"}, y)",
        &[],
    );
    export(&s.vault, &s.out).expect("export");
    let query = copy(&s, 1);
    let strings = quoted(&query);
    // Both stand in the text searched in, not in the text searched for.
    assert!(!strings[0].contains('-'), "{query}");
}

#[test]
fn hide_and_keep_take_either_spelling_and_the_check_shows_one_hit() {
    let ready = || {
        let s = one("TABLE Müller-status", &["Müller"]);
        export(&s.vault, &s.out).expect("export");
        s
    };
    let s = ready();
    let Publish::Hits(checked) = publish(&s.out, &s.repo, None).expect("publish") else {
        panic!("the field holds a note's name");
    };
    assert_eq!(checked.hits.len(), 1, "{checked:?}");
    let shown: Vec<&String> = checked.hits[0].found_in.iter().collect();
    assert_eq!(shown, ["mueller-status", "muller-status"]);
    // Every word the check shows, and the field as written, can be hidden.
    for word in ["mueller-status", "muller-status", "Müller-status"] {
        let s = ready();
        judge(&s, &format!("hide {word}\n"));
        export(&s.vault, &s.out).expect(word);
        assert!(!copy(&s, 1).contains("ller"), "{word}: {}", copy(&s, 1));
    }
    for word in ["muller", "mueller", "Müller"] {
        let s = ready();
        judge(&s, &format!("keep {word}\n"));
        let next = publish(&s.out, &s.repo, None).expect("publish");
        assert!(matches!(next, Publish::Review { .. }), "{word}: {next:?}");
    }
}

/// The reviewer's inputs on #367 at 900d821: one `keep` silenced another note
/// through a shared spelling.
#[test]
fn a_keep_does_not_silence_another_name_that_shares_a_spelling() {
    let s = one("TABLE Baer-status, bar", &["Bär", "Karin Baer"]);
    export(&s.vault, &s.out).expect("export");
    judge(&s, "keep bar\n");
    let Publish::Hits(checked) = publish(&s.out, &s.repo, None).expect("publish") else {
        panic!("`Baer-status` still holds a word of `Karin Baer`");
    };
    assert!(names(&checked).contains("baer"), "{checked:?}");
    assert!(found(&s, b"met Baer").contains("baer"));

    let s = one("LIST", &["Müller", "Muller", "Mueller"]);
    export(&s.vault, &s.out).expect("export");
    judge(&s, "keep muller\n");
    assert!(found(&s, b"Muller").is_empty());
    assert!(found(&s, b"Mueller").contains("mueller"));
}

#[test]
fn a_name_is_found_under_its_other_spellings() {
    let s = one(
        "LIST",
        &[
            "Müller",
            "Goethe",
            "Håkon",
            "Bjørn",
            "Ægir",
            "Œuvre",
            "Weiß",
            "Łódź",
            "Đặng",
            "Þór",
            "Anna O\u{308}st",
            "Søren",
        ],
    );
    export(&s.vault, &s.out).expect("export");
    for (written, name) in [
        ("Mueller", "mueller"),
        ("Göthe", "goethe"),
        ("Haakon", "haakon"),
        ("Bjorn", "bjorn"),
        ("Aegir", "aegir"),
        ("Oeuvre", "oeuvre"),
        ("Weiss", "weiss"),
        ("Lodz", "lodz"),
        ("Dang", "dang"),
        ("Thor", "thor"),
        ("ask Öst", "ost"),
        ("M&uuml;ller", "muller"),
        ("Soeren", "soeren"),
    ] {
        let hits = found(&s, written.as_bytes());
        assert!(hits.contains(name), "{written}: {hits:?}");
    }
}

/// The reviewer's guessing attack on #367 at 14e666f: a short value that can be
/// guessed from its field name showed inside every name holding its letters.
#[test]
fn a_value_that_can_be_guessed_shows_in_no_other_name() {
    const NAMES: &[&str] = &[
        "Jensen",
        "Larsen",
        "Olsen",
        "Anne-en Berg",
        "Norbert",
        "Stone",
        "no way",
        "Carlsson",
    ];
    let list: Vec<String> = NAMES.iter().map(|n| format!("\"{n}\"")).collect();
    let query = format!(
        "LIST FROM {} WHERE lang = \"en\" AND answer = \"no\" AND state = \"on\" AND contains(t, \"an\")",
        list.join(" OR ")
    );
    let s = one(&query, NAMES);
    export(&s.vault, &s.out).expect("export");
    let copy = copy(&s, 1);
    let strings = quoted(&copy);
    assert_eq!(strings.len(), NAMES.len() + 4);
    for p in &strings {
        let digits = p.strip_prefix("Name").expect("neutral name");
        assert!(
            digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()),
            "nothing but a number: {p} in {copy}"
        );
    }
}

#[test]
fn only_a_searched_text_keeps_its_non_ascii_letter_and_an_escaped_quote_stays() {
    let s = one(
        "LIST WHERE contains(a, \"Zürich\") AND b = \"Müller\" AND c = \"say \\\"hi\\\"\" AND d = \"O'Brien x\"",
        &[],
    );
    export(&s.vault, &s.out).expect("export");
    let query = copy(&s, 1);
    assert_eq!(query.matches('é').count(), 1, "{query}");
    assert!(query.contains("\\\"q\" AND d = \"Name"), "{query}");
    assert!(!query.contains(['\'', '’']), "{query}");
}

#[test]
fn a_comment_stands_apart_wherever_it_is() {
    let s = one(
        "LIST FROM \"comment 1\" OR \"Secret\" WHERE x // Secret\nSORT y",
        &[],
    );
    export(&s.vault, &s.out).expect("export");
    let query = copy(&s, 1);
    assert!(!query.contains("Secret"), "{query}");
    assert!(query.contains("WHERE x // comment "), "{query}");
    for p in quoted(&query) {
        assert!(p.starts_with("Name"), "{query}");
    }
}

#[test]
fn the_check_sees_through_accents_widths_and_escapes() {
    let s = one("LIST", &["Zürich", "Müller", "Acme", "Sofia", "会議 資料"]);
    export(&s.vault, &s.out).expect("export");
    for (written, name) in [
        ("Zurich", "zurich"),
        ("Muller", "muller"),
        ("\u{ff21}\u{ff43}\u{ff4d}\u{ff45}", "acme"),
        ("So\u{fb01}a", "sofia"),
        ("Z%C3%BCrich", "zurich"),
        ("Z\\u00fcrich", "zurich"),
        ("Z&uuml;rich", "zurich"),
        ("Z&#252;rich", "zurich"),
        ("Z&#xfc;rich", "zurich"),
        ("明日の会議です", "会議"),
    ] {
        let hits = found(&s, written.as_bytes());
        assert!(hits.contains(name), "{written}: {hits:?}");
    }
}

#[test]
fn the_check_searches_the_paths_inside_the_folder() {
    let s = one("LIST", &["Falcon"]);
    export(&s.vault, &s.out).expect("export");
    let folder = s.dir.path().join("fixtures");
    put(&folder, "falcon/a.sq", "from notes");
    let checked = check(&s.out, &folder).expect("check");
    assert!(names(&checked).contains("falcon"), "{checked:?}");
}

#[test]
fn a_vault_that_is_empty_or_elsewhere_is_not_a_clean_result() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let file = s.dir.path().join("m.txt");
    fs::write(&file, "nothing").expect("write");
    assert!(check(&s.out, &file).expect("check").warning.is_none());
    fs::rename(&s.vault, s.dir.path().join("moved")).expect("move");
    fs::create_dir_all(s.vault.join(".obsidian")).expect("empty");
    assert!(check(&s.out, &file).expect("check").warning.is_some());
    put(&s.vault, "Other.md", "x");
    assert!(check(&s.out, &file).expect("check").warning.is_some());
}

#[test]
fn what_is_already_published_is_checked_too() {
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let (_, code) = review(&s);
    put(
        &s.repo,
        "bench/compat/dataview/notes.sq",
        "from \"Bluebird\"",
    );
    let Publish::Hits(checked) = publish(&s.out, &s.repo, Some(&code)).expect("publish") else {
        panic!("the file there holds an alias");
    };
    assert!(names(&checked).contains("bluebird"), "{checked:?}");
}

#[test]
fn an_export_whose_copy_does_not_give_back_its_original_fails() {
    let s = one("LIST FROM \"Secret\" OR \"Other\"", &[]);
    export(&s.vault, &s.out).expect("export");
    let map = s.out.join("private/map.json");
    let query = copy(&s, 1);
    let strings = quoted(&query);
    // Two originals with one placeholder cannot both come back.
    let json = text(map.clone());
    let damaged = json.replacen(
        &format!("\"Secret\": \"{}\"", strings[0]),
        &format!("\"Secret\": \"{}\"", strings[1]),
        1,
    );
    assert_ne!(json, damaged);
    fs::write(map, damaged).expect("damage");
    assert!(export(&s.vault, &s.out).is_err());
}

#[cfg(unix)]
#[test]
fn links_do_not_lead_the_private_files_into_a_work_tree() {
    use std::os::unix::fs::symlink;
    let s = setup();
    export(&s.vault, &s.out).expect("export");
    let file = s.dir.path().join("q.sq");
    fs::write(&file, "x").expect("sq");
    // A link in the repository to the private folder.
    symlink(&s.out, s.repo.join("private-link")).expect("link");
    assert!(check(&s.out.join("."), &file).is_ok());
    assert!(check(&s.repo.join("private-link"), &file).is_err());
    assert!(export(&s.vault, &s.repo.join("private-link")).is_err());
    // A link in the vault to it.
    symlink(&s.out, s.vault.join("out-link")).expect("link");
    assert!(export(&s.vault, &s.vault.join("out-link")).is_err());
    fs::remove_file(s.vault.join("out-link")).expect("unlink");
    // Parts of the private folder that lead into the repository.
    for part in ["private", "copies", "private/map.json", "review.txt"] {
        let path = s.out.join(part);
        let kept = s.out.join("kept");
        fs::rename(&path, &kept).expect("aside");
        symlink(s.repo.join("leak"), &path).expect("link");
        assert!(export(&s.vault, &s.out).is_err(), "{part}");
        assert!(!s.repo.join("leak").exists(), "{part}");
        fs::remove_file(&path).expect("unlink");
        fs::rename(&kept, &path).expect("back");
    }
}

#[cfg(unix)]
#[test]
fn linked_folders_and_icloud_stubs_are_reported() {
    let s = one("LIST", &[]);
    let outside = s.dir.path().join("outside");
    put(&outside, "Hidden.md", "x");
    std::os::unix::fs::symlink(&outside, s.vault.join("Linked")).expect("link");
    put(&s.vault, "sub/.Wolfram.md.icloud", "x");
    fs::write(s.vault.join("bad.md"), b"\xfc").expect("cp1252");
    let summary = export(&s.vault, &s.out).expect("export");
    assert_eq!(
        (summary.linked, summary.not_local, summary.unreadable),
        (1, 1, 1)
    );
    let review = text(s.out.join("review.txt"));
    for file in ["Linked", "sub/.Wolfram.md.icloud", "bad.md"] {
        assert!(review.contains(file), "{file}: {review}");
    }
    let hits = found(&s, b"wolfram linked");
    assert_eq!(hits.len(), 2, "{hits:?}");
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
fn the_tool_starts_no_other_program() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (path, bytes) in snapshot(&src) {
        let code = String::from_utf8_lossy(&bytes).into_owned();
        // The workspace guard, `serat-app/tests/no_network.rs`, covers sockets.
        let word = "process::Command";
        assert!(!code.contains(word), "{word} in {}", path.display());
    }
}
