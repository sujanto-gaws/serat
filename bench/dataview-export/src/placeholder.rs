//! The private map from vault text to placeholders. A placeholder is a neutral
//! numbered name (`Name0017`), numbered in an order drawn from the operating
//! system, so it says nothing about the letters, the length, the capitals or the
//! place in the alphabet of its original. It keeps only what a query can depend
//! on: equality and case variants. A text that a function searches for also shows
//! where it stands as whole words in another, and whether it has a non-ASCII
//! letter. Nothing else is kept, because field names stay readable and a short
//! value could be guessed and then found inside every name that holds it.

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
    /// Comment bodies, apart, so that a comment never takes a name's placeholder.
    pub comments: BTreeMap<String, String>,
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

/// Whether `part` stands in `text` with no letter or digit at either side.
pub fn word_matches(text: &str, part: &str) -> Vec<usize> {
    let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.match_indices(part)
        .filter(|&(at, _)| {
            !letter(text[..at].chars().next_back())
                && !letter(text[at + part.len()..].chars().next())
        })
        .map(|(at, _)| at)
        .collect()
}

/// The stand-in for a stretch of text that holds no other original. An escaped
/// quote stays one, for the syntax of the string around it.
fn own(number: u32, text: &str, arg: bool) -> String {
    let letter = if arg && text.chars().any(|c| !c.is_ascii() && c.is_alphabetic()) {
        "é"
    } else {
        ""
    };
    let quote = if text.contains("\\\"") { "\\\"q" } else { "" };
    format!("Name{number:04}{letter}{quote}")
}

impl Placeholders {
    /// Gives every new piece a placeholder. `args` are the texts that a function
    /// searches for, `together` the pairs of such a text and another in one query,
    /// and `taken` is all the text of the export that a placeholder must not
    /// repeat, in lower case.
    pub fn assign(
        &mut self,
        pieces: &BTreeSet<(Class, String)>,
        args: &BTreeSet<String>,
        together: &BTreeSet<(String, String)>,
        taken: &str,
    ) -> Result<(), String> {
        let (comments, new): (Vec<_>, Vec<_>) = pieces
            .iter()
            .filter(|(class, text)| match class {
                Class::Comment => !self.comments.contains_key(text),
                _ => !self.forward.contains_key(text),
            })
            .partition(|(class, _)| *class == Class::Comment);
        let mut count = u32::try_from(self.comments.len()).unwrap_or(0);
        for (_, original) in shuffled(comments)? {
            loop {
                count += 1;
                if !taken.contains(&format!("comment {count}")) {
                    break;
                }
            }
            self.comments
                .insert(original.clone(), format!("comment {count}"));
        }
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
                let clash = [format!("name{next:04}"), format!("9{next:04}")]
                    .iter()
                    .any(|p| taken.contains(p.as_str()))
                    || (is_day(&key) && taken.contains(&date(next)));
                if !clash {
                    break;
                }
            }
            self.numbers.insert(key, next);
        }
        // What is searched for first, then shortest first, so a text can be built
        // around what it holds. The sort is stable: among equals the random order
        // stands.
        new.sort_by_key(|(_, text)| (!args.contains(text), text.chars().count()));
        for (class, original) in new {
            let placeholder = self.make(*class, original, args, together);
            self.forward.insert(original.clone(), placeholder);
        }
        Ok(())
    }

    /// The placeholder around the searched texts that `original` holds as whole
    /// words and shares a query with, and the positions of its own letters.
    fn compose(
        &self,
        original: &str,
        number: u32,
        args: &BTreeSet<String>,
        together: &BTreeSet<(String, String)>,
    ) -> (String, Vec<usize>) {
        let arg = args.contains(original);
        let mut inner: Vec<(&str, &str)> = self
            .forward
            .iter()
            .filter(|(o, _)| {
                together.contains(&((*o).clone(), original.to_owned()))
                    && o.chars().count() >= 2
                    && o.len() < original.len()
            })
            .map(|(o, p)| (o.as_str(), p.as_str()))
            .collect();
        inner.sort_by_key(|(o, _)| std::cmp::Reverse(o.len()));
        let mut found: Vec<(usize, usize, &str)> = Vec::new();
        for (o, p) in inner {
            for at in word_matches(original, o) {
                if found.iter().all(|&(a, b, _)| at + o.len() <= a || at >= b) {
                    found.push((at, at + o.len(), p));
                }
            }
        }
        if found.is_empty() {
            let out = own(number, original, arg);
            let mine = (0..out.chars().count()).collect();
            return (out, mine);
        }
        found.sort_unstable_by_key(|f| f.0);
        let mut parts: Vec<(String, bool)> = Vec::new();
        let mut done = 0;
        for (start, end, placeholder) in
            found
                .into_iter()
                .chain([(original.len(), original.len(), "")])
        {
            let between = &original[done..start];
            if between.chars().any(char::is_alphanumeric) {
                parts.push((own(number, between, arg), true));
            }
            if !placeholder.is_empty() {
                parts.push((placeholder.to_owned(), false));
            }
            done = end;
        }
        // Two texts never share a placeholder.
        if parts.iter().all(|(_, mine)| !mine) {
            parts.push((own(number, "", arg), true));
        }
        let mut out = String::new();
        let mut mine = Vec::new();
        for (part, is_mine) in parts {
            if !out.is_empty() {
                out.push('-');
            }
            let from = out.chars().count();
            out.push_str(&part);
            if is_mine {
                mine.extend(from..out.chars().count());
            }
        }
        (out, mine)
    }

    fn make(
        &mut self,
        class: Class,
        original: &str,
        args: &BTreeSet<String>,
        together: &BTreeSet<(String, String)>,
    ) -> String {
        let key = original.to_lowercase();
        let number = self.numbers.get(&key).copied().unwrap_or(0);
        match class {
            Class::Number => return format!("9{number:04}"),
            Class::Text if is_day(original) => return date(number),
            _ => {}
        }
        let used: BTreeSet<&str> = self.forward.values().map(String::as_str).collect();
        // The same text in another case differs from it only in case.
        let variant = self
            .forward
            .iter()
            .find(|(o, _)| o.to_lowercase() == key)
            .map(|(_, p)| p.clone());
        let (base, mine) = match variant {
            Some(p) => (p, Vec::new()),
            None => self.compose(original, number, args, together),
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
    pub fn reverse(map: &BTreeMap<String, String>) -> BTreeMap<&str, &str> {
        map.iter().map(|(o, p)| (p.as_str(), o.as_str())).collect()
    }
}
