//! The private map from vault text to placeholders. A placeholder is a neutral
//! numbered name (`Name0017`), numbered in an order drawn from the operating
//! system, so it says nothing about the letters, the length, the capitals or the
//! place in the alphabet of its original. It keeps only what a query can depend
//! on: equality, case variants, which text contains which, and whether there is a
//! space, a quote or a non-ASCII letter.

use std::collections::{BTreeMap, BTreeSet};

use crate::dql::Kind;

/// How a placeholder is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Names, tags, words and dates.
    Text,
    /// A number the owner hid, which has to stay a number.
    Number,
    /// A comment body.
    Comment,
}

impl From<Kind> for Class {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Comment => Self::Comment,
            Kind::Number => Self::Number,
            _ => Self::Text,
        }
    }
}

/// Original to placeholder, kept in the private map between runs.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Placeholders {
    /// Original text to its placeholder.
    pub forward: BTreeMap<String, String>,
    /// Lower-case original to its number.
    numbers: BTreeMap<String, u32>,
}

fn shuffle<T>(items: &mut [T]) -> Result<(), String> {
    for i in (1..items.len()).rev() {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|e| format!("no random numbers: {e}"))?;
        let j = u64::from_le_bytes(bytes) % (i as u64 + 1);
        items.swap(i, usize::try_from(j).unwrap_or(0));
    }
    Ok(())
}

/// Shuffles in the operating system's random order.
pub fn shuffled<T>(mut items: Vec<T>) -> Result<Vec<T>, String> {
    shuffle(&mut items)?;
    Ok(items)
}

fn date(n: u32) -> String {
    format!(
        "{}-{:02}-{:02}",
        1901 + n / 336,
        1 + n / 28 % 12,
        1 + n % 28
    )
}

fn is_day(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// The stand-in for a stretch of text that holds no other original.
fn own(number: u32, text: &str) -> String {
    let space = if text.chars().any(char::is_whitespace) {
        " "
    } else {
        ""
    };
    let letter = if text.chars().any(|c| !c.is_ascii() && c.is_alphabetic()) {
        "é"
    } else {
        ""
    };
    // An escaped quote stays escaped, so the string around it stays whole.
    let quote = if text.contains("\\\"") {
        "\\\"q"
    } else if text.contains("\\'") {
        "\\'q"
    } else if text.chars().any(|c| "\"'“”‘’«»".contains(c)) {
        "’q"
    } else {
        ""
    };
    format!("Name{space}{number:04}{letter}{quote}")
}

impl Placeholders {
    /// Gives every new piece a placeholder. `taken` is all the text of the export
    /// that a placeholder must not repeat, in lower case.
    pub fn assign(
        &mut self,
        pieces: &BTreeSet<(Class, String)>,
        taken: &str,
    ) -> Result<(), String> {
        let new: Vec<&(Class, String)> = pieces
            .iter()
            .filter(|(_, text)| !self.forward.contains_key(text))
            .collect();
        let mut new = shuffled(new)?;
        let keys: BTreeSet<String> = new.iter().map(|(_, t)| t.to_lowercase()).collect();
        let keys: Vec<String> = keys
            .into_iter()
            .filter(|k| !self.numbers.contains_key(k))
            .collect();
        let mut next = self.numbers.values().copied().max().unwrap_or(0);
        for key in shuffled(keys)? {
            loop {
                next += 1;
                let number = format!("{next:04}");
                let clash = [format!("name{number}"), format!("name {number}")]
                    .iter()
                    .chain(&[format!("9{number}"), format!("comment {next}")])
                    .any(|p| taken.contains(p.as_str()))
                    || (is_day(&key) && taken.contains(&date(next)));
                if !clash {
                    break;
                }
            }
            self.numbers.insert(key, next);
        }
        // Shortest first, so a text can be built around the ones it contains. The
        // sort is stable: among equals the random order stands.
        new.sort_by_key(|(_, text)| text.chars().count());
        for (class, original) in new {
            if !self.forward.contains_key(original) {
                let placeholder = self.make(*class, original);
                self.forward.insert(original.clone(), placeholder);
            }
        }
        Ok(())
    }

    /// The placeholder around the originals that `original` contains, and the
    /// positions of its own letters.
    fn compose(&self, original: &str, number: u32) -> (String, Vec<usize>) {
        let mut inner: Vec<(&str, &str)> = self
            .forward
            .iter()
            .filter(|(o, p)| {
                o.chars().count() >= 2 && o.len() < original.len() && !p.starts_with("comment ")
            })
            .map(|(o, p)| (o.as_str(), p.as_str()))
            .collect();
        inner.sort_by_key(|(o, _)| std::cmp::Reverse(o.len()));
        let mut found: Vec<(usize, usize, &str)> = Vec::new();
        for (o, p) in inner {
            for (at, _) in original.match_indices(o) {
                if found.iter().all(|&(a, b, _)| at + o.len() <= a || at >= b) {
                    found.push((at, at + o.len(), p));
                }
            }
        }
        found.sort_unstable_by_key(|f| f.0);
        let mut out = String::new();
        let mut mine = Vec::new();
        let mut done = 0;
        for (start, end, placeholder) in
            found
                .into_iter()
                .chain([(original.len(), original.len(), "")])
        {
            if start > done {
                let from = out.chars().count();
                out.push_str(&own(number, &original[done..start]));
                mine.extend(from..out.chars().count());
            }
            out.push_str(placeholder);
            done = end;
        }
        (out, mine)
    }

    fn make(&mut self, class: Class, original: &str) -> String {
        let key = original.to_lowercase();
        let number = self.numbers.get(&key).copied().unwrap_or(0);
        match class {
            Class::Comment => return format!("comment {number}"),
            Class::Number => return format!("9{number:04}"),
            Class::Text if is_day(original) => return date(number),
            Class::Text => {}
        }
        let used: BTreeSet<&str> = self.forward.values().map(String::as_str).collect();
        // The same text in another case differs from it only in case.
        let variant = self
            .forward
            .iter()
            .find(|(o, p)| o.to_lowercase() == key && !p.starts_with("comment "))
            .map(|(_, p)| p.clone());
        let (base, mine) = match variant {
            Some(p) => (p, Vec::new()),
            None => self.compose(original, number),
        };
        let letters: Vec<usize> = base
            .chars()
            .enumerate()
            .filter(|&(i, c)| c.is_ascii_alphabetic() && (mine.is_empty() || mine.contains(&i)))
            .map(|(i, _)| i)
            .collect();
        (0_u32..1 << letters.len().min(16))
            .map(|mask| {
                base.chars()
                    .enumerate()
                    .map(|(i, c)| match letters.iter().position(|&l| l == i) {
                        Some(k) if k < 16 && mask & (1 << k) != 0 => {
                            if c.is_ascii_lowercase() {
                                c.to_ascii_uppercase()
                            } else {
                                c.to_ascii_lowercase()
                            }
                        }
                        _ => c,
                    })
                    .collect::<String>()
            })
            .find(|p| !used.contains(p.as_str()))
            .unwrap_or(base)
    }

    /// Placeholder to original.
    pub fn reverse(&self) -> BTreeMap<&str, &str> {
        self.forward
            .iter()
            .map(|(o, p)| (p.as_str(), o.as_str()))
            .collect()
    }

    /// Pairs where containment differs between the originals and the
    /// placeholders, either way.
    pub fn wrong_containments(&self) -> usize {
        let text: Vec<_> = self
            .forward
            .iter()
            .filter(|(o, p)| o.chars().count() >= 2 && p.to_lowercase().starts_with("name"))
            .collect();
        text.iter()
            .map(|(a, pa)| {
                text.iter()
                    .filter(|(b, pb)| a != b && a.contains(b.as_str()) != pa.contains(pb.as_str()))
                    .count()
            })
            .sum()
    }
}
