//! The evidence table of p2-gate-protocol.md §2.1: counts read from the run.

use std::fmt::Write as _;

/// Where a case comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// §3.1.
    Runs,
    /// §3.2.
    Refused,
    /// §3.3.
    Warnings,
    /// §4.
    Provenance,
    /// lowering.md §8, generated.
    Limits,
}

const SECTIONS: [(Section, &str); 5] = [
    (Section::Runs, "queries that run (§3.1)"),
    (Section::Refused, "refused queries (§3.2)"),
    (Section::Warnings, "warn and run (§3.3)"),
    (Section::Provenance, "provenance (§4)"),
    (Section::Limits, "limit pairs (lowering.md §8)"),
];

/// How a case ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// As the document says.
    Pass,
    /// Not as the document says.
    Fail(String),
    /// Marked **Owed**, and failing as expected.
    Owed(String),
}

/// One case.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// Its section.
    pub section: Section,
    /// Its name.
    pub name: String,
    /// How it ended.
    pub verdict: Verdict,
}

/// A whole run.
#[derive(Debug, Clone)]
pub struct Report {
    /// Every case, in document order.
    pub outcomes: Vec<Outcome>,
}

impl Report {
    /// The cases that failed, `name: why`.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        self.outcomes
            .iter()
            .filter_map(|o| match &o.verdict {
                Verdict::Fail(why) => Some(format!("{}: {why}", o.name)),
                _ => None,
            })
            .collect()
    }

    /// Passed, failed and owed in `section`.
    #[must_use]
    pub fn counts(&self, section: Section) -> (usize, usize, usize) {
        let mut counts = (0, 0, 0);
        for outcome in self.outcomes.iter().filter(|o| o.section == section) {
            match outcome.verdict {
                Verdict::Pass => counts.0 += 1,
                Verdict::Fail(_) => counts.1 += 1,
                Verdict::Owed(_) => counts.2 += 1,
            }
        }
        counts
    }

    /// The table, as Markdown.
    #[must_use]
    pub fn markdown(&self) -> String {
        let mut out = format!(
            "## SQ conformance\n\nSQLite {}, INDEX_VERSION {}, {}.\n\n\
             | Cases | Total | Pass | Fail | Owed |\n|---|---|---|---|---|\n",
            serat_index::sqlite_version(),
            serat_index::INDEX_VERSION,
            std::env::consts::OS,
        );
        for (section, label) in SECTIONS {
            let (pass, fail, owed) = self.counts(section);
            let total = pass + fail + owed;
            let _ = writeln!(out, "| {label} | {total} | {pass} | {fail} | {owed} |");
        }
        out.push_str("| Dataview corpus (D2) | - | not witnessed | - | - |\n");
        for outcome in &self.outcomes {
            let (word, why) = match &outcome.verdict {
                Verdict::Pass => continue,
                Verdict::Fail(why) => ("FAIL", why),
                Verdict::Owed(why) => ("owed", why),
            };
            let _ = writeln!(out, "\n- {word} `{}`: {why}", outcome.name);
        }
        out
    }
}
