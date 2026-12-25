//! Settings: one TOML file in the platform configuration directory.
//!
//! The first thing on the cold-start critical path (architecture §3.4, first row), so
//! it obeys the rule that governs that row: **nothing here is proportional to the size
//! of the vault, and nothing here can stop the window opening.** A file that is
//! missing, unreadable, or full of nonsense yields defaults and a recorded reason; it
//! never yields an error the caller has to handle before it can paint.
//!
//! TOML rather than JSON because a user edits this by hand when something goes wrong,
//! and the platform config directory rather than the vault because it is *not* vault
//! state: C-02 says the vault survives the application, and settings that lived in
//! `.serat/` would be deleted by the rebuild that C-02 makes routine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::ipc::{SettingsProblem, ThemeSetting};

/// Directory name under the platform config root.
const DIR: &str = "Serat";

/// File name within it.
const FILE: &str = "settings.toml";

/// Everything the shell remembers between sessions.
///
/// Every field is optional and every field has a default. A settings file written by a
/// newer build is read by an older one without complaint, and a field this build does
/// not know about is dropped rather than being a parse failure — which is
/// `#[serde(default)]` plus TOML's tolerance, and is deliberate: settings are not a
/// schema (ADR-0002 is about the index, and this is not the index).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Absolute host path of the vault to reopen.
    pub last_vault: Option<String>,

    /// The note to restore, per vault root. Keyed by the canonical root because a user
    /// with two vaults expects each to reopen where they left it, and a single field
    /// would make switching vaults lose that.
    pub last_open: BTreeMap<String, String>,

    /// Window geometry.
    pub window: WindowSettings,

    /// `[editor]`.
    pub editor: EditorSettings,

    /// `[ui]`.
    pub ui: UiPreferences,

    /// User rebindings, `[keybindings]`: registry command id to CodeMirror key
    /// notation. An **empty string** means deliberately unbound (TOML has no null); a
    /// command with no entry uses the registry default (FR-PLT-05).
    pub keybindings: BTreeMap<String, String>,
}

/// `[editor]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    /// Live preview on; `false` selects split preview (FR-EDT-10).
    pub live_preview: bool,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self { live_preview: true }
    }
}

/// `[ui]`. Per machine, so it is here and never in the vault (C-02).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPreferences {
    /// The colour theme (NFR-USE-03, US-38).
    pub theme: ThemeSetting,
}

/// The longest [`SettingsProblem::found`], and the longest user-chosen part of a key.
const MAX_PROBLEM_TEXT: usize = 64;

fn clip(text: &str) -> String {
    text.chars().take(MAX_PROBLEM_TEXT).collect()
}

/// Removes `table[name]` if it does not read as `T`, and records what replaced it.
/// Removal is what applies the default: every field is `serde(default)`.
fn check<T: DeserializeOwned>(
    table: &mut toml::Table,
    name: &str,
    key: &str,
    replaced_with: &str,
    problems: &mut Vec<SettingsProblem>,
) {
    let Some(value) = table.get(name) else {
        return;
    };
    if T::deserialize(value.clone()).is_ok() {
        return;
    }
    problems.push(SettingsProblem {
        key: key.to_owned(),
        found: clip(&value.to_string()),
        replaced_with: replaced_with.to_owned(),
    });
    table.remove(name);
}

/// The table `[name]`, or `None` if it is absent or was not a table (and is reported).
fn section<'t>(
    root: &'t mut toml::Table,
    name: &str,
    problems: &mut Vec<SettingsProblem>,
) -> Option<&'t mut toml::Table> {
    check::<toml::Table>(root, name, name, "the defaults", problems);
    root.get_mut(name)?.as_table_mut()
}

/// Checks each entry of a section whose keys are the user's and values strings.
fn check_entries(
    root: &mut toml::Table,
    name: &str,
    replaced_with: &str,
    problems: &mut Vec<SettingsProblem>,
) {
    let Some(table) = section(root, name, problems) else {
        return;
    };
    for entry in table.keys().cloned().collect::<Vec<_>>() {
        let key = format!("{name}.{}", clip(&entry));
        check::<String>(table, &entry, &key, replaced_with, problems);
    }
}

/// Every known value of the wrong type, removed from `root` and reported. Keys this
/// build does not know are left alone: a newer build may have written them.
///
/// A field added to [`Settings`] needs its line here; without one, a bad value
/// costs the whole file, which is reported too.
fn replace_malformed(root: &mut toml::Table) -> Vec<SettingsProblem> {
    let mut problems = Vec::new();
    let p = &mut problems;
    let window = WindowSettings::default();

    check::<String>(root, "last_vault", "last_vault", "none", p);
    check_entries(root, "last_open", "not set", p);
    check_entries(root, "keybindings", "the default binding", p);
    if let Some(table) = section(root, "window", p) {
        let width = window.width.to_string();
        let height = window.height.to_string();
        check::<f64>(table, "width", "window.width", &width, p);
        check::<f64>(table, "height", "window.height", &height, p);
    }
    if let Some(table) = section(root, "editor", p) {
        let live = EditorSettings::default().live_preview.to_string();
        check::<bool>(table, "live_preview", "editor.live_preview", &live, p);
    }
    if let Some(table) = section(root, "ui", p) {
        check::<ThemeSetting>(table, "theme", "ui.theme", "system", p);
    }
    problems
}

/// The longest command id or key notation accepted. Settings are hand-editable; this
/// only stops a runaway string from a bad caller reaching the file.
pub const MAX_BINDING_TEXT: usize = 128;

/// Window geometry, restored before the window is created.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    /// Logical width.
    pub width: f64,
    /// Logical height.
    pub height: f64,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            width: 1280.0,
            height: 820.0,
        }
    }
}

/// Settings as they were loaded, and anything that went wrong loading them.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The settings to use. Always present, defaults if nothing else.
    pub settings: Settings,
    /// Where they were read from, or would be written to.
    pub path: Option<PathBuf>,
    /// Why the file on disk was not used, if it was not.
    ///
    /// Not an error return, because there is no caller that could usefully handle it:
    /// the window opens either way. Reported so a user whose settings silently stopped
    /// applying can find out why.
    pub problem: Option<String>,
    /// The same, one entry per replaced value, for the webview (task #263).
    pub problems: Vec<SettingsProblem>,
}

/// Copies a file with a value that cannot be used to `<name>.toml.bad` (one,
/// overwritten), before any save can replace what the user wrote. Returns what
/// happened, for the log.
fn keep_bad_copy(path: &Path) -> String {
    let bad = path.with_extension("toml.bad");
    // Serat's own settings, outside the vault (ADR-0018 item 4).
    #[allow(clippy::disallowed_methods)]
    match std::fs::copy(path, &bad) {
        Ok(_) => format!("a copy is kept at {}", bad.display()),
        Err(err) => format!("no copy could be kept at {}: {err}", bad.display()),
    }
}

impl Loaded {
    /// Defaults, because the whole of `path` could not be used.
    fn unusable(path: &Path, why: &str, detail: &str) -> Self {
        let kept = keep_bad_copy(path);
        Self {
            settings: Settings::default(),
            path: Some(path.to_path_buf()),
            problem: Some(format!("{} {why}: {detail}; {kept}", path.display())),
            problems: vec![SettingsProblem {
                key: String::new(),
                found: clip(detail.lines().next().unwrap_or_default()),
                replaced_with: "the defaults".to_owned(),
            }],
        }
    }
}

impl Settings {
    /// Where the settings file lives, or `None` on a system with no config directory.
    #[must_use]
    pub fn default_path() -> Option<PathBuf> {
        Some(dirs::config_dir()?.join(DIR).join(FILE))
    }

    /// Load from the platform config directory.
    #[must_use]
    pub fn load() -> Loaded {
        match Self::default_path() {
            Some(path) => {
                let mut loaded = Self::load_from(&path);
                loaded.path = Some(path);
                loaded
            }
            None => Loaded {
                settings: Self::default(),
                path: None,
                problem: Some(
                    "no platform configuration directory; settings are not persisted".to_owned(),
                ),
                problems: Vec::new(),
            },
        }
    }

    /// Load from a specific file. Absent is not a problem; unreadable and malformed
    /// are, and both still return usable settings. A value of the wrong type costs
    /// only itself; a file that is not TOML costs every value.
    #[must_use]
    pub fn load_from(path: &Path) -> Loaded {
        let defaults = || Loaded {
            settings: Self::default(),
            path: Some(path.to_path_buf()),
            problem: None,
            problems: Vec::new(),
        };

        // Serat's own settings, outside the vault (ADR-0018 item 4).
        #[allow(clippy::disallowed_methods)]
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return defaults(),
            Err(err) => return Loaded::unusable(path, "could not be read", &err.to_string()),
        };

        let invalid = "is not valid settings, so defaults are in use";
        let mut table = match toml::from_str::<toml::Table>(&text) {
            Ok(table) => table,
            Err(err) => return Loaded::unusable(path, invalid, &err.to_string()),
        };
        let problems = replace_malformed(&mut table);
        match Self::deserialize(table) {
            Ok(settings) => Loaded {
                settings,
                problem: (!problems.is_empty()).then(|| {
                    let list: Vec<String> = problems
                        .iter()
                        .map(|p| {
                            format!("{} is {}, so {} is in use", p.key, p.found, p.replaced_with)
                        })
                        .collect();
                    format!(
                        "{}: {}; {}",
                        path.display(),
                        list.join("; "),
                        keep_bad_copy(path)
                    )
                }),
                problems,
                ..defaults()
            },
            Err(err) => Loaded::unusable(path, invalid, &err.to_string()),
        }
    }

    /// Write to `path`, creating the directory if it is absent.
    ///
    /// Temp-file-and-rename for the same reason `serat-vault` writes notes that way: a
    /// power cut during a save must not leave a settings file that is neither the old
    /// one nor the new one. This never runs on the critical path — the shell saves
    /// after it is usable, and on shutdown.
    ///
    /// # Errors
    ///
    /// Any filesystem failure, as a sentence. The caller logs it; there is nothing
    /// else to do, and a user whose config directory is read-only should still be able
    /// to edit notes.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("{} could not be created: {err}", parent.display()))?;

        let text = toml::to_string_pretty(self)
            .map_err(|err| format!("settings do not serialise: {err}"))?;
        let temp = path.with_extension("toml.tmp");
        std::fs::write(&temp, text)
            .map_err(|err| format!("{} could not be written: {err}", temp.display()))?;
        std::fs::rename(&temp, path).map_err(|err| {
            format!(
                "{} could not be renamed over {}: {err}",
                temp.display(),
                path.display()
            )
        })
    }

    /// The note to restore for `vault_root`, if any.
    #[must_use]
    pub fn last_open_for(&self, vault_root: &Path) -> Option<&str> {
        self.last_open.get(&key(vault_root)).map(String::as_str)
    }

    /// Remember which note is open in `vault_root`.
    pub fn remember_open(&mut self, vault_root: &Path, note: &str) {
        self.last_vault = Some(vault_root.display().to_string());
        self.last_open.insert(key(vault_root), note.to_owned());
    }
}

/// Vault roots are keyed by their display form, normalised to forward slashes so the
/// same vault does not acquire two entries because one session spelled it with
/// backslashes.
fn key(vault_root: &Path) -> String {
    vault_root.display().to_string().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> crate::TestDir {
        let dir =
            crate::test_temp_dir().join(format!("serat-settings-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        crate::TestDir::new(dir)
    }

    #[test]
    fn an_absent_file_is_defaults_and_not_a_problem() {
        let dir = temp_dir("absent");
        let loaded = Settings::load_from(&dir.join("nothing-here.toml"));
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.problem.is_none(), "{:?}", loaded.problem);
    }

    #[test]
    fn a_malformed_file_yields_defaults_and_says_so_rather_than_failing_the_start() {
        // The mutation to worry about is someone making this a `Result` that `main`
        // propagates: a stray character in a TOML file then stops the application from
        // opening at all, which is the opposite of design goal 5.
        let dir = temp_dir("malformed");
        let path = dir.join("settings.toml");
        std::fs::write(&path, "last_vault = [ this is not toml").expect("write");

        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.settings, Settings::default());
        let problem = loaded.problem.expect("a malformed file is reported");
        assert!(problem.contains("settings.toml.bad"), "{problem}");

        // Loading does not touch the file, and the copy survives the save that does.
        let original = "last_vault = [ this is not toml";
        assert_eq!(std::fs::read_to_string(&path).expect("read"), original);
        loaded.settings.save_to(&path).expect("save");
        let bad = dir.join("settings.toml.bad");
        assert_eq!(std::fs::read_to_string(&bad).expect("copy"), original);
    }

    #[test]
    fn the_theme_defaults_to_system_and_round_trips() {
        let dir = temp_dir("theme");
        let path = dir.join("settings.toml");
        // A file from before the setting existed.
        std::fs::write(&path, "[editor]\nlive_preview = false\n").expect("write");
        let loaded = Settings::load_from(&path);
        assert!(loaded.problem.is_none(), "{:?}", loaded.problem);
        assert_eq!(loaded.settings.ui.theme, ThemeSetting::System);

        for (theme, line) in [
            (ThemeSetting::System, "theme = \"system\""),
            (ThemeSetting::Light, "theme = \"light\""),
            (ThemeSetting::Dark, "theme = \"dark\""),
        ] {
            let mut settings = Settings::default();
            settings.ui.theme = theme;
            settings.save_to(&path).expect("save");
            let text = std::fs::read_to_string(&path).expect("read");
            assert!(text.contains("[ui]") && text.contains(line), "{text}");
            let loaded = Settings::load_from(&path);
            assert!(loaded.problem.is_none(), "{:?}", loaded.problem);
            assert_eq!(loaded.settings.ui.theme, theme);
        }
    }

    #[test]
    fn a_malformed_theme_is_system_and_reported_and_the_rest_of_the_file_holds() {
        let dir = temp_dir("theme-bad");
        let path = dir.join("settings.toml");
        for bad in ["\"sepia\"", "\"Dark\"", "3", "[\"dark\"]"] {
            let text = format!("last_vault = \"/v\"\n[ui]\ntheme = {bad}\n");
            std::fs::write(&path, &text).expect("write");
            let loaded = Settings::load_from(&path);
            assert_eq!(loaded.settings.ui.theme, ThemeSetting::System, "{bad}");
            assert_eq!(loaded.settings.last_vault.as_deref(), Some("/v"), "{bad}");
            let problem = loaded.problem.expect("reported");
            assert!(problem.contains("ui.theme"), "{problem}");
            assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
        }
    }

    #[test]
    fn a_bad_theme_and_an_unknown_key_give_one_problem_and_usable_settings() {
        let dir = temp_dir("problems");
        let path = dir.join("settings.toml");
        std::fs::write(
            &path,
            "last_vault = \"/v\"\nfrom_p4 = true\n[ui]\ntheme = \"sepia\"\nzoom = 2\n",
        )
        .expect("write");

        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.settings.last_vault.as_deref(), Some("/v"));
        assert_eq!(loaded.settings.ui.theme, ThemeSetting::System);
        assert_eq!(
            loaded.problems,
            [SettingsProblem {
                key: "ui.theme".to_owned(),
                found: "\"sepia\"".to_owned(),
                replaced_with: "system".to_owned(),
            }],
            "a key from a newer build is not a replaced value"
        );
    }

    #[test]
    fn every_wrongly_typed_value_is_replaced_on_its_own_and_listed() {
        let dir = temp_dir("problems-all");
        let path = dir.join("settings.toml");
        let long = "é".repeat(200);
        std::fs::write(
            &path,
            format!(
                "last_vault = 7\nlast_open = {{ \"/a\" = \"one.md\", \"/b\" = 2 }}\n\
                 [window]\nwidth = \"{long}\"\nheight = 600\n\
                 [editor]\nlive_preview = \"no\"\n\
                 [keybindings]\n\"editor.save\" = false\n\"search.open\" = \"Mod-p\"\n"
            ),
        )
        .expect("write");

        let loaded = Settings::load_from(&path);
        let keys: Vec<&str> = loaded.problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "last_vault",
                "last_open./b",
                "keybindings.editor.save",
                "window.width",
                "editor.live_preview"
            ]
        );
        assert!(
            loaded
                .problems
                .iter()
                .all(|p| p.found.chars().count() <= MAX_PROBLEM_TEXT)
        );
        let settings = loaded.settings;
        assert_eq!(settings.last_vault, None);
        assert_eq!(settings.last_open_for(Path::new("/a")), Some("one.md"));
        assert_eq!(settings.keybindings.len(), 1);
        assert!((settings.window.height - 600.0).abs() < f64::EPSILON);
        assert_eq!(settings.window.width, WindowSettings::default().width);
        assert!(settings.editor.live_preview);
    }

    #[test]
    fn a_section_that_is_not_a_table_and_a_file_that_is_not_toml_are_listed() {
        let dir = temp_dir("problems-whole");
        let path = dir.join("settings.toml");
        std::fs::write(&path, "last_vault = \"/v\"\nui = 3\n").expect("write");
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.problems.len(), 1);
        assert_eq!(loaded.problems[0].key, "ui");
        assert_eq!(loaded.settings.last_vault.as_deref(), Some("/v"));

        std::fs::write(&path, "last_vault = [ this is not toml").expect("write");
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.problems.len(), 1);
        assert_eq!(loaded.problems[0].key, "", "empty key: the whole file");
        assert!(!loaded.problems[0].found.is_empty());
    }

    #[test]
    fn a_bad_value_or_bad_encoding_is_copied_and_a_good_file_is_not() {
        let dir = temp_dir("bad-copy");
        let path = dir.join("settings.toml");
        let bad = dir.join("settings.toml.bad");
        std::fs::write(&path, "[editor]\nlive_preview = true\n").expect("write");
        let _ = Settings::load_from(&path);
        assert!(!bad.exists());

        for bytes in [&b"# mine\n[ui]\ntheme = 3\n"[..], &b"\xff\xfe"[..]] {
            std::fs::write(&path, bytes).expect("write");
            assert_eq!(Settings::load_from(&path).problems.len(), 1);
            assert_eq!(std::fs::read(&bad).expect("copy"), bytes, "overwritten");
        }
    }

    #[test]
    fn a_file_written_by_a_newer_build_still_loads() {
        let dir = temp_dir("forward");
        let path = dir.join("settings.toml");
        std::fs::write(
            &path,
            "last_vault = \"D:/vault\"\nsomething_from_p4 = true\n\n[window]\nwidth = 900.0\nheight = 600.0\n",
        )
        .expect("write");

        let loaded = Settings::load_from(&path);
        assert!(loaded.problem.is_none(), "{:?}", loaded.problem);
        assert_eq!(loaded.settings.last_vault.as_deref(), Some("D:/vault"));
        assert!((loaded.settings.window.width - 900.0).abs() < f64::EPSILON);
    }

    #[test]
    fn round_trips_through_the_file() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("settings.toml");
        let mut settings = Settings::default();
        settings.remember_open(Path::new(r"D:\Projects\vault"), "10-projects/serat.md");
        settings.save_to(&path).expect("save");

        let loaded = Settings::load_from(&path);
        assert!(loaded.problem.is_none(), "{:?}", loaded.problem);
        assert_eq!(loaded.settings, settings);
        assert_eq!(
            loaded
                .settings
                .last_open_for(Path::new("D:/Projects/vault")),
            Some("10-projects/serat.md"),
            "a vault spelled with backslashes and one spelled with slashes are one vault"
        );
    }

    #[test]
    fn two_vaults_keep_two_open_notes() {
        let mut settings = Settings::default();
        settings.remember_open(Path::new("/a"), "one.md");
        settings.remember_open(Path::new("/b"), "two.md");
        assert_eq!(settings.last_open_for(Path::new("/a")), Some("one.md"));
        assert_eq!(settings.last_open_for(Path::new("/b")), Some("two.md"));
    }
}
