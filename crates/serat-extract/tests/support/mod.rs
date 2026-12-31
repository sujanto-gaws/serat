//! A vault, a directory of worker links and the test child behind them. The child is
//! `serat-extract-spike` of `serat-extract-worker`, which speaks the contract when it
//! is run through a link called `serat-extract-<format>`; the name of the link's
//! directory chooses how it behaves.

#![allow(dead_code, reason = "each test binary uses a part of it")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use serat_core::{AssetLocator, ContentHash, ExtractionOutcome, VaultError, VaultPath};
use serat_extract::Extractor;
use serat_extract::contract::{Format, Limits};

/// Build the test child once and say where it is.
pub fn test_child() -> &'static Path {
    static CHILD: OnceLock<PathBuf> = OnceLock::new();
    CHILD.get_or_init(|| worker_binary("serat-extract-spike"))
}

/// Build one binary of `serat-extract-worker`, in this test's own profile, and say
/// where it is.
pub fn worker_binary(name: &str) -> PathBuf {
    let mut build = Command::new(env!("CARGO"));
    build
        .args([
            "build",
            "-p",
            "serat-extract-worker",
            "--bin",
            name,
            "--message-format=json",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    if !cfg!(debug_assertions) {
        build.arg("--release");
    }
    let out = build.output().expect("cargo runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| message["target"]["name"] == name)
        .find_map(|message| message["executable"].as_str().map(PathBuf::from))
        .expect("the binary's path")
}

/// Put `binary` into `dir` as the worker `name`. A link on Linux; on Windows a copy,
/// because a link there needs a privilege and the confinement's grant would land on
/// the build's own file.
pub fn install(binary: &Path, dir: &Path, name: &str) {
    let to = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    #[cfg(unix)]
    std::os::unix::fs::symlink(binary, to).expect("link");
    #[cfg(windows)]
    std::fs::copy(binary, to).map(drop).expect("copy");
}

/// Files straight under one directory.
pub struct Root(pub PathBuf);

impl AssetLocator for Root {
    fn locate(&self, path: &VaultPath) -> Result<PathBuf, VaultError> {
        Ok(self.0.join(path.as_str()))
    }
}

pub struct Rig {
    pub dir: tempfile::TempDir,
}

impl Rig {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("vault")).expect("vault");
        Self { dir }
    }

    pub fn vault(&self) -> PathBuf {
        self.dir.path().join("vault")
    }

    pub fn serat(&self) -> PathBuf {
        self.vault().join(".serat")
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> (VaultPath, ContentHash) {
        std::fs::write(self.vault().join(name), bytes).expect("asset");
        (VaultPath::new(name).expect("path"), hash_of(bytes))
    }

    /// A worker directory in which every format behaves as `mode`.
    pub fn workers(&self, mode: &str) -> PathBuf {
        let dir = self.dir.path().join("workers").join(mode);
        if !dir.exists() {
            std::fs::create_dir_all(&dir).expect("workers");
            for format in Format::ALL {
                install(test_child(), &dir, &format.worker_name());
            }
        }
        dir
    }

    pub fn extractor(&self, mode: &str) -> Extractor {
        self.with_limits(mode, Limits::default())
    }

    pub fn with_limits(&self, mode: &str, limits: Limits) -> Extractor {
        Extractor::new(
            self.workers(mode),
            self.serat(),
            Arc::new(Root(self.vault())),
            limits,
        )
        .expect("extractor")
    }

    /// Every file under the cache, temporary ones included, the clean-up stamp not.
    pub fn cache_files(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut todo = vec![self.serat().join("extract")];
        while let Some(dir) = todo.pop() {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    todo.push(entry.path());
                } else if entry.file_name() != "cleaned" {
                    found.push(entry.path());
                }
            }
        }
        found
    }
}

pub fn hash_of(bytes: &[u8]) -> ContentHash {
    ContentHash::from_bytes(*blake3::hash(bytes).as_bytes())
}

/// The text of each block of an extraction that succeeded.
pub fn texts(outcome: ExtractionOutcome) -> Vec<String> {
    match outcome {
        ExtractionOutcome::Extracted { blocks, .. } => {
            blocks.map(|block| block.expect("readable").text).collect()
        }
        other => panic!("not extracted: {other:?}"),
    }
}
