//! Declared types (FR-STR-01, FR-STR-02; ADR-0021): what a type note declares, the
//! rules it is validated against, and the [`SchemaProvider`] the query compiler and
//! the write path read it through.
//!
//! serat-parse reads a type note into a [`RawTypeNote`], [`declare`] validates it,
//! and serat-index stores the result. Nothing here does I/O.

use serde::{Deserialize, Serialize};

use crate::refused::RefusalReason;

use crate::coerce::{self, ScalarKind};
use crate::fold::fold_case;

/// The `type` value that makes a note a type note, and so a name no type may take.
pub const TYPE_NOTE: &str = "type";

/// One declared field. A list is `list` with `kind` the kind of its items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSpec {
    /// The key, compared exactly.
    pub name: String,
    /// The kind of the value, or of each item.
    pub kind: ScalarKind,
    /// Declared `list`.
    pub list: bool,
    /// A note without it is reported.
    pub required: bool,
    /// The enumeration, compared exactly with the literal.
    pub values: Option<Vec<String>>,
    /// Used only when Serat creates the field; never written to the index.
    pub default: Option<Vec<String>>,
}

/// One type's declaration, in the field order of its note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeSpec {
    /// The type name, compared exactly with a note's `type`.
    pub name: String,
    /// The fields. List order is the field order (FR-VIW-08).
    pub fields: Vec<FieldSpec>,
}

impl TypeSpec {
    /// The declaration of `key`, if the type has one.
    #[must_use]
    pub fn field(&self, key: &str) -> Option<&FieldSpec> {
        self.fields.iter().find(|field| field.name == key)
    }
}

/// The active declarations, as one read of them.
///
/// The query compiler takes its kinds from this (ADR-0022), and a view asks it whether
/// a missing field may be created (FR-VIW-08). How often a key occurs in one note is a
/// fact about that note's rows, not about the schema, and is not asked here.
pub trait SchemaProvider {
    /// The active declaration of `name`; `None` if the name is not declared.
    fn type_spec(&self, name: &str) -> Option<&TypeSpec>;

    /// The hash of that declaration, which a compiled query carries (ADR-0021 §5).
    fn spec_hash(&self, name: &str) -> Option<&str>;

    /// Every active declaration, by name. A query on an untyped source consults all.
    fn type_specs(&self) -> Vec<&TypeSpec>;

    /// Whether a view may create `key` on a note of type `name`: only a declared
    /// scalar field (ADR-0008, "Amendment 1, narrowed for views").
    fn may_create(&self, name: &str, key: &str) -> bool {
        self.type_spec(name)
            .and_then(|spec| spec.field(key))
            .is_some_and(|field| !field.list)
    }
}

/// One value in a type note's `fields` entry, as written, quotes removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawValue {
    /// A scalar.
    Scalar(String),
    /// A flow or block list of scalars.
    List(Vec<String>),
}

/// One entry of `fields`, before validation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawEntry {
    /// The entry's keys in order.
    pub keys: Vec<(String, RawValue)>,
    /// Set when the entry holds something that is not a flat map.
    pub broken: bool,
}

/// What serat-parse read from a type note's frontmatter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawTypeNote {
    /// The note-level `name`, if it has one.
    pub name: Option<String>,
    /// The entries of `fields`; `None` if it is missing or not a list of maps.
    pub fields: Option<Vec<RawEntry>>,
}

/// A type note after validation: one row of the index's `types` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declaration {
    /// The name the note declares, or tried to.
    pub name: String,
    /// The name came from the file stem, so a rename changes it.
    pub name_from_file: bool,
    /// `None` if the note declares nothing valid.
    pub spec: Option<TypeSpec>,
    /// Refused entries and notices, for display.
    pub problems: Vec<Problem>,
}

/// Something [`declare`] has to say about a type note. Stored in `types.problems_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// Something was refused; `false`: a remark.
    pub refused: bool,
    /// The field it is about, when the entry names one.
    pub field: Option<String>,
    /// In words, for display.
    pub text: String,
}

impl Problem {
    fn refused(field: Option<&str>, text: String) -> Self {
        Self {
            refused: true,
            field: field.map(str::to_owned),
            text,
        }
    }

    fn remark(field: Option<&str>, text: String) -> Self {
        Self {
            refused: false,
            field: field.map(str::to_owned),
            text,
        }
    }
}

/// The name of a type note that has no `name` key.
#[must_use]
pub fn name_from_stem(stem: &str) -> String {
    fold_case(stem)
}

/// Validate a type note (ADR-0021 decision 1). `stem` is its file name without the
/// extension.
///
/// The name `type` is reserved: the index never puts such a declaration in force, and
/// says so when the type notes are read.
///
/// An empty `values` or `default` (`values:`, which YAML reads as nothing, or `[]`) is
/// the key left out, not an enumeration nothing belongs to.
///
/// An entry with anything invalid in it is refused whole and reported; the others
/// stand. There is no last-good declaration: the result depends on these bytes only.
#[must_use]
pub fn declare(raw: &RawTypeNote, stem: &str) -> Declaration {
    let written = raw.name.as_deref().filter(|name| !name.is_empty());
    let name = written.map_or_else(|| name_from_stem(stem), str::to_owned);
    let mut problems = Vec::new();
    let mut spec = None;
    // A type named [`TYPE_NOTE`] is read like any other, so that renaming a file-named
    // one loses nothing; the index never puts it in force.
    if let Some(entries) = &raw.fields {
        let mut fields: Vec<FieldSpec> = Vec::new();
        for (at, entry) in entries.iter().enumerate() {
            match field_spec(entry, &mut problems) {
                Ok(field) if fields.iter().any(|f| f.name == field.name) => {
                    let text =
                        format!("field `{}` is declared twice; the first stands", field.name);
                    problems.push(Problem::refused(Some(&field.name), text));
                }
                Ok(field) => {
                    if !is_inline_key(&field.name) {
                        let text =
                            format!("field `{}` can only be written in frontmatter", field.name);
                        problems.push(Problem::remark(Some(&field.name), text));
                    }
                    fields.push(field);
                }
                Err(why) => {
                    let text = format!("entry {} refused: {why}", at + 1);
                    problems.push(Problem::refused(entry_name(entry), text));
                }
            }
        }
        spec = Some(TypeSpec {
            name: name.clone(),
            fields,
        });
    } else {
        let text = "`fields` is missing or is not a list of maps".to_owned();
        problems.push(Problem::refused(None, text));
    }
    Declaration {
        name,
        name_from_file: written.is_none(),
        spec,
        problems,
    }
}

fn is_inline_key(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The `name` an entry of `fields` was given, if it is one value.
fn entry_name(entry: &RawEntry) -> Option<&str> {
    entry.keys.iter().find_map(|(key, value)| match value {
        RawValue::Scalar(value) if key == "name" => Some(value.as_str()),
        _ => None,
    })
}

fn field_spec(entry: &RawEntry, problems: &mut Vec<Problem>) -> Result<FieldSpec, String> {
    if entry.broken {
        return Err("it is not a flat map".to_owned());
    }
    for (at, (key, _)) in entry.keys.iter().enumerate() {
        if entry.keys[..at].iter().any(|(k, _)| k == key) {
            return Err(format!("`{key}` is given twice"));
        }
        if !["name", "type", "items", "required", "values", "default"].contains(&key.as_str()) {
            let text = format!("unknown key `{key}` ignored");
            problems.push(Problem::remark(entry_name(entry), text));
        }
    }
    let get = |key: &str| entry.keys.iter().find(|(k, _)| k == key).map(|(_, v)| v);
    let scalar = |key: &str| match get(key) {
        None => Ok(None),
        Some(RawValue::Scalar(value)) => Ok(Some(value.as_str())),
        Some(RawValue::List(_)) => Err(format!("`{key}` is a list")),
    };

    let name = scalar("name")?.ok_or("it has no name")?;
    if name == TYPE_NOTE {
        return Err(format!("`{TYPE_NOTE}` cannot be declared"));
    }
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!("`{name}` is not a frontmatter key"));
    }
    let scalar_kind = |word: &str| {
        ScalarKind::from_declared(word).ok_or_else(|| format!("`{word}` is not a kind"))
    };
    let (list, kind) = match scalar("type")? {
        Some("list") => (
            true,
            scalar("items")?.map_or(Ok(ScalarKind::Text), scalar_kind)?,
        ),
        other => {
            if get("items").is_some() {
                return Err("`items` is for a list".to_owned());
            }
            (false, other.map_or(Ok(ScalarKind::Text), scalar_kind)?)
        }
    };
    let required = match scalar("required")? {
        None => false,
        Some(word) => coerce::boolean(word).ok_or("`required` is not true or false")?,
    };
    let coerces = |value: &String| {
        if coerce::accepts(kind, value) {
            Ok(())
        } else {
            Err(format!("`{value}` is not a {}", kind.declared()))
        }
    };
    let given = |key: &str| get(key).filter(|v| !matches!(v, RawValue::List(l) if l.is_empty()));
    let values = match given("values") {
        None => None,
        Some(RawValue::List(values)) => {
            values.iter().try_for_each(coerces)?;
            Some(values.clone())
        }
        Some(RawValue::Scalar(_)) => return Err("`values` is not a list".to_owned()),
    };
    let default = match given("default") {
        None => None,
        Some(RawValue::Scalar(value)) => Some(vec![value.clone()]),
        Some(RawValue::List(items)) if list => Some(items.clone()),
        Some(RawValue::List(_)) => return Err("`default` is a list".to_owned()),
    };
    for value in default.iter().flatten() {
        coerces(value)?;
        if values
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(value))
        {
            return Err(format!("the default `{value}` is not in `values`"));
        }
    }
    Ok(FieldSpec {
        name: name.to_owned(),
        kind,
        list,
        required,
        values,
        default,
    })
}

/// Something about a note that its type says is wrong (FR-STR-01). Derived when it is
/// read; nothing stores it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Violation {
    /// A value that does not coerce; it is kept as text.
    NotCoercible {
        /// The key.
        field: String,
        /// The literal as written.
        value: String,
        /// What the type declares.
        expected: ScalarKind,
    },
    /// A required field the note does not have.
    Missing {
        /// The key.
        field: String,
    },
    /// A value outside the enumeration.
    NotInValues {
        /// The key.
        field: String,
        /// The literal as written.
        value: String,
    },
    /// A scalar field with more than one value.
    SeveralValues {
        /// The key.
        field: String,
        /// How many the note has.
        count: u32,
    },
    /// The note has a value for the key that Serat cannot read, or could read only in
    /// part, so it has no property (task #379).
    Unreadable {
        /// The key.
        field: String,
        /// Why.
        reason: RefusalReason,
    },
    /// No type has this name, but one differs only in case.
    TypeCase {
        /// The note's `type`.
        written: String,
        /// The declared name.
        declared: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(keys: &[(&str, &str)]) -> RawEntry {
        RawEntry {
            keys: keys
                .iter()
                .map(|&(k, v)| {
                    let value = match v.strip_prefix('*') {
                        Some(items) => {
                            RawValue::List(items.split(',').map(str::to_owned).collect())
                        }
                        None => RawValue::Scalar(v.to_owned()),
                    };
                    (k.to_owned(), value)
                })
                .collect(),
            broken: false,
        }
    }

    fn declared(entries: Vec<RawEntry>) -> Declaration {
        declare(
            &RawTypeNote {
                name: None,
                fields: Some(entries),
            },
            "Project",
        )
    }

    #[test]
    fn the_stem_names_an_unnamed_type() {
        let found = declared(vec![]);
        assert_eq!(
            (found.name.as_str(), found.name_from_file),
            ("project", true)
        );
        assert_eq!(found.spec.expect("spec").fields, []);
        assert_eq!(declare(&RawTypeNote::default(), "x").spec, None);
    }

    #[test]
    fn an_empty_values_or_default_is_left_out() {
        let found = declared(vec![RawEntry {
            keys: ["values", "default"]
                .map(|k| (k.to_owned(), RawValue::List(Vec::new())))
                .into_iter()
                .chain([("name".to_owned(), RawValue::Scalar("a".to_owned()))])
                .collect(),
            broken: false,
        }]);
        let field = &found.spec.expect("spec").fields[0];
        assert_eq!((&field.values, &field.default), (&None, &None));
        assert!(found.problems.is_empty());
    }

    #[test]
    fn an_invalid_entry_is_refused_whole_and_the_others_stand() {
        let bad = [
            vec![("type", "text")],
            vec![("name", "type")],
            vec![("name", "a b")],
            vec![("name", "a"), ("type", "link")],
            vec![("name", "a"), ("items", "number")],
            vec![("name", "a"), ("type", "list"), ("items", "list")],
            vec![("name", "a"), ("required", "yes")],
            vec![("name", "a"), ("values", "x")],
            vec![("name", "a"), ("type", "number"), ("values", "*1,two")],
            vec![("name", "a"), ("type", "date"), ("default", "soon")],
            vec![("name", "a"), ("values", "*x,y"), ("default", "z")],
            vec![("name", "a"), ("default", "*x")],
            vec![("name", "a"), ("name", "b")],
        ];
        for keys in bad {
            let found = declared(vec![entry(&keys), entry(&[("name", "kept")])]);
            let fields = found.spec.expect("spec").fields;
            assert_eq!(fields.len(), 1, "{keys:?}: {:?}", found.problems);
            assert_eq!(found.problems.len(), 1, "{keys:?}");
        }
    }

    #[test]
    fn a_duplicate_keeps_the_first_and_unknown_keys_and_names_are_reported() {
        let found = declared(vec![
            entry(&[("name", "a"), ("type", "number"), ("colour", "red")]),
            entry(&[("name", "a")]),
            entry(&[("name", "échéance"), ("type", "list"), ("items", "date")]),
        ]);
        let spec = found.spec.expect("spec");
        assert_eq!(spec.fields.len(), 2);
        assert_eq!(spec.fields[0].kind, ScalarKind::Number);
        assert!(spec.fields[1].list);
        assert_eq!(found.problems.len(), 3, "{:?}", found.problems);
    }
}
