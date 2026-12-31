//! Reads a vault: the names that must not reach the repository, and the queries.
//! Nothing here opens a file for writing.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use comrak::nodes::NodeValue;
use comrak::{Arena, Options, parse_document};
use unicode_normalization::UnicodeNormalization;

/// What a found piece of code is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Source {
    /// A fenced `dataview` block.
    Block,
    /// An inline DQL expression.
    Inline,
    /// A `dataviewjs` block: counted, never copied (D3).
    JsBlock,
    /// An inline JavaScript expression: counted, never copied (D3).
    JsInline,
}

impl Source {
    /// Whether it belongs to the population of the gate.
    pub fn is_dql(self) -> bool {
        matches!(self, Self::Block | Self::Inline)
    }

    /// Its name in the manifest.
    pub fn name(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Inline => "inline",
            Self::JsBlock => "dataviewjs",
            Self::JsInline => "inline-js",
        }
    }
}

/// One query and where it stands.
#[derive(Debug)]
pub struct Found {
    /// What it is.
    pub source: Source,
    /// The vault-relative path of its note.
    pub path: String,
    /// The line it starts on.
    pub line: usize,
    /// Its text, with LF line endings. Empty for JavaScript.
    pub text: String,
}

/// Everything read from one vault.
#[derive(Debug, Default)]
pub struct Vault {
    /// The queries, in path then line order.
    pub queries: Vec<Found>,
    /// Vault-relative paths of all files.
    pub files: BTreeSet<String>,
    /// Vault-relative paths of all folders.
    pub folders: BTreeSet<String>,
    /// File stems, folder names, aliases, titles and tag segments.
    pub names: BTreeSet<String>,
    /// Lines that open a `dataview` fence by a plain text search.
    pub raw_fences: usize,
    /// Lines of inline DQL by a plain text search.
    pub raw_inline: usize,
    /// Notes that could not be read as text.
    pub unreadable: Vec<String>,
    /// Links to folders, which are not followed.
    pub linked: Vec<String>,
    /// Files that are only in iCloud.
    pub not_local: Vec<String>,
    /// Query fences that never close, or that hold another fence.
    pub broken: Vec<String>,
}

struct Settings {
    inline: String,
    inline_js: String,
    js_keyword: String,
}

impl Settings {
    fn read(root: &Path) -> io::Result<Self> {
        let mut settings = Self {
            inline: "=".into(),
            inline_js: "$=".into(),
            js_keyword: "dataviewjs".into(),
        };
        let file = root.join(".obsidian/plugins/dataview/data.json");
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(settings),
            Err(e) => return Err(e),
        };
        let json: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| io::Error::other("Dataview's data.json is not valid JSON"))?;
        for (key, slot) in [
            ("inlineQueryPrefix", &mut settings.inline),
            ("inlineJsQueryPrefix", &mut settings.inline_js),
            ("dataviewJsKeyword", &mut settings.js_keyword),
        ] {
            if let Some(value) = json.get(key).and_then(|v| v.as_str())
                && !value.is_empty()
            {
                value.clone_into(slot);
            }
        }
        Ok(settings)
    }
}

/// Reads the vault at `root`. Folders starting with a dot are skipped, and links
/// to folders are not followed.
pub fn read(root: &Path) -> io::Result<Vault> {
    let settings = Settings::read(root)?;
    let mut vault = Vault::default();
    walk(root, "", &settings, &mut vault)?;
    vault
        .queries
        .sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Ok(vault)
}

fn walk(dir: &Path, prefix: &str, settings: &Settings, vault: &mut Vault) -> io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{prefix}{name}");
        // iCloud leaves `.Name.md.icloud` where a file is not on this computer.
        if let Some(real) = name
            .strip_prefix('.')
            .and_then(|n| n.strip_suffix(".icloud"))
        {
            let stem = real.rsplit_once('.').map_or(real, |(stem, _)| stem);
            vault.names.insert(stem.to_owned());
            vault.not_local.push(rel);
            continue;
        }
        if name.starts_with('.') {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_symlink() && entry.path().is_dir() {
            vault.names.insert(name);
            vault.linked.push(rel);
            continue;
        }
        if kind.is_dir() {
            vault.names.insert(name);
            vault.folders.insert(rel.clone());
            walk(&entry.path(), &format!("{rel}/"), settings, vault)?;
            continue;
        }
        let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, ""));
        vault.names.insert(stem.to_owned());
        vault.files.insert(rel.clone());
        let ext = ext.to_ascii_lowercase();
        if ext != "md" && ext != "canvas" {
            continue;
        }
        let Ok(text) = fs::read(entry.path())
            .map_err(|e| e.to_string())
            .and_then(|bytes| crate::text::decode(&bytes))
        else {
            vault.unreadable.push(rel);
            continue;
        };
        if ext == "md" {
            note(&rel, &text, settings, vault);
        } else if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
            let cards = json.get("nodes").and_then(|n| n.as_array());
            for card in cards.into_iter().flatten() {
                if let Some(text) = card.get("text").and_then(|t| t.as_str()) {
                    note(&rel, text, settings, vault);
                }
            }
        } else {
            vault.unreadable.push(rel);
        }
    }
    Ok(())
}

fn note(path: &str, text: &str, settings: &Settings, vault: &mut Vault) {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let body = frontmatter(&text, &mut vault.names);
    let offset = text[..text.len() - body.len()].matches('\n').count();
    for line in body.lines() {
        let start = line.trim_start_matches([' ', '\t', '>', '-', '*', '+']);
        let info = start.trim_start_matches(['`', '~']);
        if start.len() - info.len() >= 3 && info.split_whitespace().next() == Some("dataview") {
            vault.raw_fences += 1;
        }
        let inline = format!("`{}", settings.inline);
        vault.raw_inline += line.matches(&inline).count();
        for word in line.split_whitespace() {
            if let Some(tag) = word.strip_prefix('#') {
                add_tag(tag, &mut vault.names);
            }
        }
    }

    let mut options = Options::default();
    options.extension.table = true;
    options.extension.footnotes = true;
    let arena = Arena::new();
    let root = parse_document(&arena, body, &options);
    for node in root.descendants() {
        let data = node.data.borrow();
        let line = offset + data.sourcepos.start.line;
        let (source, text) = match &data.value {
            NodeValue::CodeBlock(block) if block.fenced => {
                let first = block.info.split_whitespace().next();
                let query = first == Some("dataview") || first == Some(&settings.js_keyword);
                let inside = block.literal.lines().any(|l| {
                    let l = l.trim_start_matches([' ', '\t', '>']);
                    l.starts_with("```") || l.starts_with("~~~")
                });
                let holds_query =
                    block.literal.contains("```dataview") || block.literal.contains("~~~dataview");
                if (query && (inside || !block.closed)) || (!block.closed && holds_query) {
                    vault.broken.push(format!("{path} line {line}"));
                    continue;
                }
                match block.info.split_whitespace().next() {
                    Some("dataview") => (Source::Block, block.literal.trim_end().to_owned()),
                    Some(word) if word == settings.js_keyword => (Source::JsBlock, String::new()),
                    _ => continue,
                }
            }
            NodeValue::Code(code) => {
                let code = code.literal.trim();
                // JavaScript first: one prefix can begin with the other.
                if code.starts_with(&settings.inline_js) {
                    (Source::JsInline, String::new())
                } else if let Some(query) = code.strip_prefix(&settings.inline) {
                    let text = format!("{} {}", settings.inline, query.trim());
                    (Source::Inline, text)
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        vault.queries.push(Found {
            source,
            path: path.to_owned(),
            line,
            text,
        });
    }
}

fn add_tag(tag: &str, names: &mut BTreeSet<String>) {
    let tag: String = tag
        .nfc()
        .take_while(|&c| c.is_alphanumeric() || "_-/".contains(c))
        .collect();
    for part in tag.split('/') {
        if part.chars().any(char::is_alphabetic) {
            names.insert(part.to_owned());
        }
    }
}

/// Takes aliases, titles and tags from the frontmatter and returns the body. A
/// plain line reader: it may take too much, which only adds to the leak check.
fn frontmatter<'a>(text: &'a str, names: &mut BTreeSet<String>) -> &'a str {
    let Some(rest) = text.strip_prefix("---\n") else {
        return text;
    };
    let Some(end) = rest.find("\n---") else {
        return text;
    };
    let mut key = String::new();
    for line in rest[..end].lines() {
        let value = if let Some(item) = line.trim_start().strip_prefix("- ") {
            item
        } else if let Some((k, v)) = line.split_once(':') {
            key = k.trim().to_ascii_lowercase();
            v
        } else {
            continue;
        };
        if !matches!(key.as_str(), "alias" | "aliases" | "tag" | "tags" | "title") {
            continue;
        }
        for item in value.trim().trim_matches(['[', ']']).split(',') {
            let item = item.trim().trim_matches(['"', '\'', '#']);
            if item.is_empty() {
                continue;
            }
            if key.starts_with("tag") {
                add_tag(item, names);
            } else {
                names.insert(item.to_owned());
            }
        }
    }
    let after = &rest[end + 4..];
    after.strip_prefix('\n').unwrap_or(after)
}
