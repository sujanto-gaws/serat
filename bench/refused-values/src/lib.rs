//! Counts the frontmatter values Serat cannot read (task #381; FR-STR-01, US-09).
//!
//! The output is pasted into a public repository, so [`Counts`] holds numbers only and
//! its text is built from them and from literals in this file. Nothing read from the
//! vault, and no error, is ever formatted.

use std::fmt;
use std::panic::{self, AssertUnwindSafe};

use serat_core::{
    FieldOwner, FieldSource, FieldValue, NoteKind, NoteParser, ParsedNote, RefusalReason,
    RefusedKey, VaultError, VaultPath,
};
use serat_vault::Vault;

/// Scalar values in the first column, list items in the second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pair {
    /// A key's own value.
    pub values: u64,
    /// Items of lists.
    pub items: u64,
}

/// Everything the tool reports.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Note files the walk found.
    pub notes: u64,
    /// Notes read and parsed.
    pub read: u64,
    /// Not downloaded, so not read.
    pub online_only: u64,
    /// The read failed.
    pub unreadable: u64,
    /// The parser refused the file, or panicked.
    pub not_parsed: u64,
    /// Names the walk refuses.
    pub names_refused: u64,
    /// Read notes with anything refused.
    pub notes_with_refusal: u64,
    /// Values and list items read as fields.
    pub read_fields: Pair,
    /// Indexed as [`RefusalReason::ALL`].
    pub reasons: [Pair; RefusalReason::ALL.len()],
    /// Those of `continued` that are quoted values.
    pub continued_quoted: Pair,
    /// Scalar values that give no field.
    pub values_without_field: u64,
    /// Lists that give no field.
    pub lists_lost: u64,
    /// Of those, the ones with a single refused item.
    pub lists_lost_to_one_item: u64,
    /// Flow lists read with a refused item.
    pub lists_read_in_part: u64,
    /// Keys with a space.
    pub keys_space: u64,
    /// Keys with a dot.
    pub keys_dot: u64,
    /// Quoted keys.
    pub keys_quoted: u64,
    /// Keys with another character, and no space or dot.
    pub keys_other: u64,
    /// Lines read as a field today with no space after the first colon.
    pub keys_no_space: u64,
    /// Fields read from lines below a value.
    pub false_keys: u64,
    /// Of those, `type`.
    pub false_types: u64,
    /// Notes with such a field.
    pub notes_with_false_key: u64,
    /// Notes with such a `type`.
    pub notes_with_false_type: u64,
}

/// Stop a panic from printing: its message can quote the text being parsed.
pub fn silence_panics() {
    panic::set_hook(Box::new(|_| {}));
}

/// Read every note the vault walk finds, never downloading one.
///
/// # Errors
///
/// The vault's root cannot be listed.
pub fn count(vault: &Vault, parser: &dyn NoteParser) -> Result<Counts, VaultError> {
    let mut counts = Counts::default();
    for entry in vault.walk()? {
        if entry.kind != NoteKind::Note {
            continue;
        }
        counts.notes += 1;
        // Opening a named pipe would wait for someone to write to it.
        if !is_regular_file(vault, &entry.path) {
            counts.unreadable += 1;
            continue;
        }
        let note = match vault.read(&entry.path) {
            Ok(note) => note,
            Err(VaultError::NotLocal { .. }) => {
                counts.online_only += 1;
                continue;
            }
            Err(_) => {
                counts.unreadable += 1;
                continue;
            }
        };
        let parsed =
            panic::catch_unwind(AssertUnwindSafe(|| parser.parse(&entry.path, &note.bytes)));
        match parsed {
            Ok(Ok(parsed)) => counts.add(&parsed),
            _ => counts.not_parsed += 1,
        }
    }
    counts.names_refused = vault.refusals().len() as u64;
    Ok(counts)
}

/// Whether `path` is a regular file, asked without opening it.
fn is_regular_file(vault: &Vault, path: &VaultPath) -> bool {
    vault.resolve(path).is_ok_and(|absolute| {
        // `resolve` has judged the path; this is the `lstat` of what it returned.
        #[allow(clippy::disallowed_methods)]
        let metadata = std::fs::symlink_metadata(absolute);
        metadata.is_ok_and(|metadata| metadata.is_file())
    })
}

impl Counts {
    fn add(&mut self, note: &ParsedNote) {
        self.read += 1;
        for field in &note.fields {
            if field.source != FieldSource::Frontmatter || field.owner != FieldOwner::Note {
                continue;
            }
            match field.value {
                FieldValue::List(_) => self.read_fields.items += field.literals.len() as u64,
                _ => self.read_fields.values += 1,
            }
        }

        self.notes_with_refusal += u64::from(!note.refused.is_empty());
        let (mut false_keys, mut false_types) = (0, 0);
        for found in &note.refused {
            false_keys += u64::from(found.false_keys);
            false_types += u64::from(found.false_types);
            match found.bad_key {
                Some(RefusedKey::Space) => self.keys_space += 1,
                Some(RefusedKey::Dot) => self.keys_dot += 1,
                Some(RefusedKey::Quoted) => self.keys_quoted += 1,
                Some(RefusedKey::Other) => self.keys_other += 1,
                Some(RefusedKey::NoSpace) => self.keys_no_space += 1,
                None if found.items.is_empty() => {
                    self.reasons[found.reason as usize].values += 1;
                    self.continued_quoted.values += u64::from(found.continued_quoted);
                    self.values_without_field += u64::from(!found.stored);
                }
                None => {
                    let mut refused = 0;
                    for &(reason, n) in &found.items {
                        self.reasons[reason as usize].items += u64::from(n);
                        refused += u64::from(n);
                    }
                    self.continued_quoted.items += u64::from(found.continued_quoted);
                    if found.stored {
                        self.lists_read_in_part += 1;
                    } else {
                        self.lists_lost += 1;
                        self.lists_lost_to_one_item += u64::from(refused == 1);
                    }
                }
            }
        }
        self.false_keys += false_keys;
        self.false_types += false_types;
        self.notes_with_false_key += u64::from(false_keys > 0);
        self.notes_with_false_type += u64::from(false_types > 0);
    }
}

impl fmt::Display for Counts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let one =
            |f: &mut fmt::Formatter<'_>, label: &str, n: u64| writeln!(f, "{label:<44}{n:>9}");
        let two = |f: &mut fmt::Formatter<'_>, label: &str, pair: Pair| {
            writeln!(f, "{label:<44}{:>9}{:>12}", pair.values, pair.items)
        };

        writeln!(f, "Frontmatter values Serat cannot read")?;
        one(f, "notes found", self.notes)?;
        one(f, "notes read", self.read)?;
        one(f, "not read: online only", self.online_only)?;
        one(f, "not read: could not be read", self.unreadable)?;
        one(f, "not read: could not be parsed", self.not_parsed)?;
        one(f, "names the vault walk refuses", self.names_refused)?;
        one(f, "notes with something not read", self.notes_with_refusal)?;

        writeln!(f, "\n{:<44}{:>9}{:>12}", "", "values", "list items")?;
        two(f, "read today, whole or in part", self.read_fields)?;
        for reason in RefusalReason::ALL {
            let all = self.reasons[reason as usize];
            if reason == RefusalReason::Continued {
                let quoted = self.continued_quoted;
                let plain = Pair {
                    values: all.values.saturating_sub(quoted.values),
                    items: all.items.saturating_sub(quoted.items),
                };
                two(f, "continued: plain or open flow list", plain)?;
                two(f, "continued: quoted", quoted)?;
            } else {
                two(f, reason.name(), all)?;
            }
        }

        writeln!(f)?;
        one(
            f,
            "values that give no property at all",
            self.values_without_field,
        )?;
        one(f, "lists lost whole", self.lists_lost)?;
        one(
            f,
            "  of these, lost to one item",
            self.lists_lost_to_one_item,
        )?;
        one(
            f,
            "[...] lists read with an item not as written",
            self.lists_read_in_part,
        )?;
        one(f, "keys with a space", self.keys_space)?;
        one(f, "keys with a dot", self.keys_dot)?;
        one(f, "quoted keys", self.keys_quoted)?;
        one(f, "possible keys with another character", self.keys_other)?;
        one(f, "no space after the first colon", self.keys_no_space)?;
        one(
            f,
            "false keys read from lines below a value",
            self.false_keys,
        )?;
        one(f, "  of these, type", self.false_types)?;
        one(f, "notes with a false key", self.notes_with_false_key)?;
        one(f, "notes with a false type", self.notes_with_false_type)
    }
}
