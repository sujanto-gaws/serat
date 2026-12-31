//! Nothing but the hosted tests and the desktop check turns `windows-workers` on
//! (#258; ADR-0024 Amendment 9). A release build with it does not compile; this holds
//! the manifests to the rest.

use std::path::{Path, PathBuf};

const FEATURE: &str = "windows-workers";

fn manifests(under: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(under).expect("read_dir") {
        let path = entry.expect("entry").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if path.is_dir() {
            if !name.starts_with('.') && name != "target" && name != "node_modules" {
                manifests(&path, found);
            }
        } else if name == "Cargo.toml" || (name.starts_with("tauri") && name.ends_with(".json")) {
            found.push(path);
        }
    }
}

#[test]
fn no_manifest_turns_windows_workers_on() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    manifests(&root, &mut found);
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let own = own.canonicalize().expect("own manifest");
    let mut seen_own = false;
    for path in found {
        let text = std::fs::read_to_string(&path).expect("read");
        let named: Vec<_> = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#') && line.contains(FEATURE))
            .collect();
        if path.canonicalize().expect("path") == own {
            seen_own = true;
            // Declared, and in no list: not in `default` either.
            assert_eq!(named, ["windows-workers = []"]);
        } else {
            assert!(named.is_empty(), "{}: {named:?}", path.display());
        }
    }
    assert!(seen_own);
}
