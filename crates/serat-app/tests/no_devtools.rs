//! NFR-SEC-01 and NFR-SEC-05 (TC-297, task #482): Serat itself does not give the shipped
//! window developer tools or browser arguments. Either can open a debugging port, and whoever
//! reaches it controls the page and every command granted to it. The environment Serat is
//! started with is out of scope (threat model, task #480).
//!
//! 1. **Developer tools.** No build without dev-dependencies resolves a `devtools` feature of
//!    the web view stack, on any desktop target, and no release profile turns debug assertions
//!    on, which turns the developer tools on without the feature.
//! 2. **Browser arguments.** Neither `tauri.conf.json` nor `serat-app`'s code names them, and
//!    there is no second configuration file to name them in.
//!
//! Each check has a test that it fails on what it forbids. What is not covered: flags given on
//! a build command line (`--features`, `--config`, `TAURI_CONFIG`).

// Test code reads its own sources (ADR-0018 C1).
#![allow(clippy::disallowed_methods)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

// ---------------------------------------------------------------------------
// 1. Developer tools
// ---------------------------------------------------------------------------

/// The three desktop targets Serat ships on (C-07, charter).
const TARGETS: &[&str] = &[
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
];

/// The crates that have a `devtools` feature between the application and the web view.
const WEBVIEW_STACK: &[&str] = &["tauri", "tauri-runtime", "tauri-runtime-wry", "wry"];

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn repo_root() -> PathBuf {
    manifest_dir()
        .join("..")
        .join("..")
        .canonicalize()
        .expect("repository root")
}

/// `package|features` lines of everything the workspace builds for `target`.
///
/// `--workspace --all-features` so that a feature of any member that leads to `devtools`
/// counts, whether or not it is on by default. Dev-dependencies are left out: they are not
/// in a release build. As in `no_network.rs`: `--locked` and not `--offline`.
fn resolved_features(target: &str) -> String {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let output = Command::new(cargo)
        .current_dir(repo_root())
        .args(["tree", "--workspace", "--all-features", "--locked"])
        .args(["-e", "normal,build", "--target", target])
        .args(["--prefix", "none", "-f", "{p}|{f}"])
        .output()
        .expect("run cargo tree");
    assert!(
        output.status.success(),
        "cargo tree for {target} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8")
}

/// The enabled features of each [`WEBVIEW_STACK`] crate in a `{p}|{f}` listing. A repeated
/// line ends in ` (*)`; two versions of a crate are merged.
fn webview_features(listing: &str) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in listing.lines() {
        let Some((package, features)) = line.split_once('|') else {
            continue;
        };
        let name = package.split_whitespace().next().unwrap_or_default();
        if WEBVIEW_STACK.contains(&name) {
            let features = features.trim_end().trim_end_matches("(*)").trim();
            found
                .entry(name.to_owned())
                .or_default()
                .extend(features.split(',').map(str::to_owned));
        }
    }
    found
}

#[test]
fn no_build_of_the_workspace_resolves_a_devtools_feature() {
    for target in TARGETS {
        let found = webview_features(&resolved_features(target));
        // Not vacuous: the whole stack is there, with the features we know are on.
        for name in WEBVIEW_STACK {
            assert!(found.contains_key(*name), "{target}: {name} is not listed");
        }
        assert!(
            found["tauri"].iter().any(|f| f == "custom-protocol"),
            "{target}: the listing is not the one this test reads: {found:?}"
        );
        for (name, features) in &found {
            assert!(
                !features.iter().any(|f| f == "devtools"),
                "{target}: `{name}` is built with `devtools` (NFR-SEC-01, NFR-SEC-05). \
                 `cargo tree --workspace --all-features -e features,normal,build \
                 --target {target} -i {name}` shows who asks for it"
            );
        }
    }
}

/// The profiles of the root manifest, other than `dev` and `test`, that set
/// `debug-assertions = true` anywhere (also for one package).
fn profiles_with_debug_assertions(manifest: &str) -> Vec<String> {
    fn sets_it(table: &toml::Table) -> bool {
        table.iter().any(|(key, value)| {
            (key == "debug-assertions" && value.as_bool() == Some(true))
                || value.as_table().is_some_and(sets_it)
        })
    }
    let manifest: toml::Table = manifest.parse().expect("a TOML manifest");
    let Some(profiles) = manifest.get("profile").and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    profiles
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "dev" | "test"))
        .filter(|(_, profile)| profile.as_table().is_some_and(sets_it))
        .map(|(name, _)| name.clone())
        .collect()
}

#[test]
fn no_release_profile_turns_debug_assertions_on() {
    let manifest = std::fs::read_to_string(repo_root().join("Cargo.toml")).expect("manifest");
    assert!(manifest.contains("[workspace]"), "not the root manifest");
    assert_eq!(
        profiles_with_debug_assertions(&manifest),
        Vec::<String>::new(),
        "wry and tauri turn the developer tools on under debug assertions (NFR-SEC-05)"
    );
}

#[test]
fn the_developer_tools_checks_fail_on_what_they_forbid() {
    let found = webview_features(
        "tauri v2.0.0|custom-protocol,devtools\nwry v0.55.1|os-webview,devtools (*)\n\
         serde v1.0.0|devtools\n",
    );
    assert_eq!(found["tauri"], ["custom-protocol", "devtools"]);
    assert_eq!(found["wry"], ["os-webview", "devtools"]);
    assert!(!found.contains_key("serde"));

    for bad in [
        "[profile.release]\ndebug-assertions = true",
        "[profile.release.package.wry]\ndebug-assertions = true",
        "[profile.shipped]\ninherits = \"release\"\ndebug-assertions = true",
    ] {
        assert!(!profiles_with_debug_assertions(bad).is_empty(), "{bad}");
    }
    for fine in [
        "[profile.dev]\ndebug-assertions = true",
        "[profile.release]\ndebug-assertions = false",
    ] {
        assert!(profiles_with_debug_assertions(fine).is_empty(), "{fine}");
    }
}

// ---------------------------------------------------------------------------
// 2. Browser arguments
// ---------------------------------------------------------------------------

/// Upper-case spellings: the window builder's and wry's method, the environment variable
/// (its name is not case-sensitive on Windows), and the WebView2 option.
const ARGUMENT_NEEDLES: &[&str] = &["ADDITIONAL_BROWSER_ARG", "ADDITIONALBROWSERARG"];

/// The line numbers of the non-comment lines of `source` that name browser arguments.
fn lines_naming_arguments(source: &str) -> Vec<usize> {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .filter(|(_, line)| {
            let line = line.to_uppercase();
            ARGUMENT_NEEDLES.iter().any(|needle| line.contains(needle))
        })
        .map(|(index, _)| index + 1)
        .collect()
}

/// What in a Tauri configuration gives the window browser arguments, or the build the
/// `devtools` feature (`build.features`, which the Tauri CLI hands to cargo).
fn configuration_offences(conf: &str) -> Vec<String> {
    fn walk(value: &serde_json::Value, at: &str, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    let at = format!("{at}/{key}");
                    // Tauri reads `additionalBrowserArgs` and `additional-browser-args`.
                    if key.replace(['-', '_'], "").to_lowercase() == "additionalbrowserargs" {
                        out.push(at.clone());
                    }
                    walk(value, &at, out);
                }
            }
            serde_json::Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    walk(value, &format!("{at}/{index}"), out);
                }
            }
            _ => {}
        }
    }
    let conf: serde_json::Value = serde_json::from_str(conf).expect("a JSON configuration");
    let mut out = Vec::new();
    walk(&conf, "", &mut out);
    if let Some(features) = conf["build"]["features"].as_array()
        && features
            .iter()
            .any(|f| f.as_str().is_some_and(|f| f.ends_with("devtools")))
    {
        out.push("/build/features".to_owned());
    }
    out
}

/// Whether `name` is a configuration file Tauri reads beside `tauri.conf.json`: the JSON5
/// and TOML forms and the per-platform files, which are merged over it.
fn is_other_configuration(name: &str) -> bool {
    let name = name.to_lowercase();
    name != "tauri.conf.json"
        && name.starts_with("tauri.")
        && (name.ends_with(".json") || name.ends_with(".json5") || name.ends_with(".toml"))
}

#[test]
fn the_tauri_configuration_gives_the_window_no_browser_arguments() {
    let conf = include_str!("../tauri.conf.json");
    assert!(conf.contains("\"frontendDist\""), "not the configuration");
    assert_eq!(
        configuration_offences(conf),
        Vec::<String>::new(),
        "tauri.conf.json (NFR-SEC-01, NFR-SEC-05)"
    );
    let others: Vec<String> = std::fs::read_dir(manifest_dir())
        .expect("the crate folder")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| is_other_configuration(name))
        .collect();
    assert!(
        others.is_empty(),
        "a second Tauri configuration file, which this test does not read: {others:?}"
    );
}

#[test]
fn serat_app_code_names_no_browser_arguments() {
    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a source folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    // What is built into the application or an example of it; not the tests, this one
    // among them.
    let mut files = vec![manifest_dir().join("build.rs")];
    rust_files(&manifest_dir().join("src"), &mut files);
    rust_files(&manifest_dir().join("examples"), &mut files);
    let mut builder_seen = false;
    let mut offences = Vec::new();
    for file in &files {
        let source = std::fs::read_to_string(file).expect("utf-8 source");
        builder_seen |= source.contains("WebviewWindowBuilder::new");
        for line in lines_naming_arguments(&source) {
            offences.push(format!("{}:{line}", file.display()));
        }
    }
    assert!(
        builder_seen,
        "the window builder is not in what was scanned"
    );
    assert!(
        offences.is_empty(),
        "serat-app names browser arguments (NFR-SEC-01, NFR-SEC-05):\n{}",
        offences.join("\n")
    );
}

#[test]
fn the_browser_argument_checks_fail_on_what_they_forbid() {
    for code in [
        "    .additional_browser_args(\"--remote-debugging-port=9222\")",
        "builder.with_additional_browser_args(args)",
        "child.env(\"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS\", args);",
        "child.env(\"webview2_additional_browser_arguments\", args);",
        "options.SetAdditionalBrowserArguments(args)?;",
    ] {
        assert_eq!(lines_naming_arguments(code), [1], "{code}");
    }
    assert!(lines_naming_arguments("// no additional_browser_args here").is_empty());

    for conf in [
        r#"{"app":{"windows":[{"additionalBrowserArgs":"--x"}]}}"#,
        r#"{"app":{"windows":[{"additional-browser-args":"--x"}]}}"#,
        r#"{"build":{"features":["tauri/devtools"]}}"#,
    ] {
        assert_eq!(configuration_offences(conf).len(), 1, "{conf}");
    }
    assert!(configuration_offences(r#"{"app":{"windows":[]}}"#).is_empty());

    for name in [
        "tauri.windows.conf.json",
        "tauri.conf.json5",
        "Tauri.toml",
        "Tauri.linux.toml",
    ] {
        assert!(is_other_configuration(name), "{name}");
    }
    for name in ["tauri.conf.json", "Cargo.toml", "build.rs"] {
        assert!(!is_other_configuration(name), "{name}");
    }
}
