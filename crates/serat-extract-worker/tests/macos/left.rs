//! The crash reports the probes make the system write, and the copies of the test program
//! that they are named after. The job deletes its own.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use super::chain::{spike, unique};
use super::report::body;

/// A copy of the test program under a name of its own, which is what its reports are
/// named after. macOS may stop writing reports for one name.
pub struct ProbeCopy(pub PathBuf);

impl ProbeCopy {
    pub fn new(probe: &str) -> Self {
        let name = format!("{probe}-{}", &unique()[..8]);
        // Beside the program that probe 0 starts, so that the profile holds for both.
        let path = spike().with_file_name(name);
        fs::copy(spike(), &path).expect("copy the test program");
        Self(path)
    }

    pub fn name(&self) -> &str {
        self.0.file_name().and_then(|n| n.to_str()).expect("a name")
    }
}

impl Drop for ProbeCopy {
    fn drop(&mut self) {
        drop(fs::remove_file(&self.0));
    }
}

fn folders() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").expect("HOME");
    vec![
        Path::new(&home).join("Library/Logs/DiagnosticReports"),
        PathBuf::from("/Library/Logs/DiagnosticReports"),
        PathBuf::from("/cores"),
    ]
}

fn files(folder: &Path, found: &mut BTreeSet<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, found);
        } else {
            found.insert(path);
        }
    }
}

pub fn all() -> BTreeSet<PathBuf> {
    let mut all = BTreeSet::new();
    for folder in folders() {
        files(&folder, &mut all);
    }
    all
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The process a report is about.
pub fn pid_of(report: &str) -> Option<u32> {
    u32::try_from(body(report)?["pid"].as_u64()?).ok()
}

pub fn delete(path: &Path) {
    if let Err(e) = fs::remove_file(path) {
        // The name alone: the log is public, and a path can hold the user's name.
        println!(
            "RESULT: could not delete the report {}: {e}",
            file_name(path)
        );
    }
}

/// Deletes the reports whose name starts with `name`, and those of `/usr/bin/time` for
/// one of `timers` (it ends by the signal its child ended by). Reports are written after
/// the process is gone, so it waits until no new one has come for 15 s, at most 90 s.
/// Says how many there were.
pub fn sweep(name: &str, timers: &[u32]) -> usize {
    let ours = || -> BTreeSet<PathBuf> {
        all()
            .into_iter()
            .filter(|path| {
                let file = file_name(path);
                file.starts_with(name)
                    || (file.starts_with("time-")
                        && fs::read_to_string(path)
                            .ok()
                            .and_then(|text| pid_of(&text))
                            .is_some_and(|pid| timers.contains(&pid)))
            })
            .collect()
    };
    let (start, mut quiet, mut found) = (Instant::now(), Instant::now(), ours());
    while quiet.elapsed() < Duration::from_secs(15) && start.elapsed() < Duration::from_secs(90) {
        thread::sleep(Duration::from_secs(1));
        let now = ours();
        if now != found {
            (quiet, found) = (Instant::now(), now);
        }
    }
    for path in &found {
        delete(path);
    }
    println!("RESULT: deleted {} crash reports of {name}", found.len());
    found.len()
}

/// Sweeps when dropped, so that a probe that fails leaves none either.
pub struct Swept {
    pub copy: ProbeCopy,
    pub timers: Vec<u32>,
}

impl Swept {
    pub fn new(probe: &str) -> Self {
        Self {
            copy: ProbeCopy::new(probe),
            timers: Vec::new(),
        }
    }
}

impl Drop for Swept {
    fn drop(&mut self) {
        sweep(self.copy.name(), &self.timers);
    }
}
