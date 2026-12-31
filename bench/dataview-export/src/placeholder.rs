//! The private map from vault text to placeholders. One original always gets the
//! same placeholder and two originals never share one. A placeholder mirrors its
//! original character by character: a space, a punctuation mark or a quote stays,
//! a letter or digit becomes a different one, a non-ASCII character becomes a
//! different non-ASCII one, and an upper-case position stays upper case. A text
//! that contains another is built around that one's placeholder.

use std::collections::{BTreeMap, BTreeSet};

use crate::dql::Kind;

/// How a placeholder is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Names, tags, words, numbers and dates.
    Text,
    /// A comment body, which changes no result and keeps no shape.
    Comment,
}

impl From<Kind> for Class {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Comment => Self::Comment,
            _ => Self::Text,
        }
    }
}

/// Original to placeholder, kept in the private map between runs.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Placeholders {
    /// Original text to its placeholder.
    pub forward: BTreeMap<String, String>,
    draws: u64,
    comments: u32,
    dates: u32,
}

const NON_ASCII: [char; 24] = [
    'à', 'á', 'â', 'ã', 'ä', 'å', 'ç', 'è', 'é', 'ê', 'ë', 'ì', 'í', 'î', 'ï', 'ñ', 'ò', 'ó', 'ô',
    'õ', 'ö', 'ù', 'ú', 'û',
];
const MARKS: [char; 5] = ['\u{300}', '\u{301}', '\u{302}', '\u{303}', '\u{308}'];
const QUOTES: &str = "“”‘’«»";

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn fold(text: &str) -> Vec<char> {
    text.chars().map(lower).collect()
}

/// `original`'s upper-case positions, applied to `base`.
fn cased(base: &[char], original: &str) -> String {
    let mut upper = original.chars().map(char::is_uppercase);
    base.iter()
        .map(|&c| {
            if upper.next() == Some(true) {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

fn position(haystack: &[char], needle: &[char]) -> Vec<usize> {
    haystack
        .windows(needle.len())
        .enumerate()
        .filter_map(|(at, w)| (w == needle).then_some(at))
        .collect()
}

impl Placeholders {
    fn draw(&mut self) -> usize {
        // splitmix64: spread, repeatable, and unrelated to the original.
        self.draws += 1;
        let mut z = self.draws.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) >> 40).unwrap_or(0)
    }

    fn other(&mut self, pool: &[char], not: char) -> char {
        loop {
            let c = pool[self.draw() % pool.len()];
            if c != not {
                return c;
            }
        }
    }

    fn stand_in(&mut self, c: char) -> char {
        const LETTERS: [char; 26] = [
            'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q',
            'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z',
        ];
        const DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
        if c.is_ascii_alphabetic() {
            self.other(&LETTERS, c)
        } else if c.is_ascii_digit() {
            self.other(&DIGITS, c)
        } else if c.is_ascii() || c.is_whitespace() || QUOTES.contains(c) {
            c
        } else if ('\u{300}'..='\u{36f}').contains(&c) {
            self.other(&MARKS, c)
        } else {
            self.other(&NON_ASCII, c)
        }
    }

    /// Gives every new piece a placeholder. `taken` holds, in lower case, what a
    /// placeholder must not equal: the vault's names, what stays in clear and
    /// DQL's own words.
    pub fn assign(&mut self, pieces: &BTreeSet<(Class, String)>, taken: &BTreeSet<String>) {
        let mut taken = taken.clone();
        taken.extend(pieces.iter().map(|(_, p)| p.to_lowercase()));
        taken.extend(self.forward.keys().map(|o| o.to_lowercase()));
        let mut new: Vec<&(Class, String)> = pieces
            .iter()
            .filter(|(_, text)| !self.forward.contains_key(text))
            .collect();
        // Shortest first, so a text can be built around the ones it contains.
        new.sort_by_key(|(_, text)| (text.chars().count(), text.to_lowercase(), text.clone()));
        for (class, original) in new {
            if self.forward.contains_key(original) {
                continue;
            }
            let placeholder = match class {
                Class::Comment => {
                    self.comments += 1;
                    format!("comment {}", self.comments)
                }
                Class::Text => self.make(original, &taken),
            };
            self.forward.insert(original.clone(), placeholder);
        }
    }

    fn make(&mut self, original: &str, taken: &BTreeSet<String>) -> String {
        let key = fold(original);
        // The same text in another case keeps its letters and changes only case.
        let same = self
            .forward
            .iter()
            .find(|(o, _)| fold(o) == key)
            .map(|(_, p)| fold(p));
        if let Some(base) = same {
            return cased(&base, original);
        }
        let used: BTreeSet<Vec<char>> = self.forward.values().map(|p| fold(p)).collect();
        if is_day(original) {
            loop {
                let n = self.dates;
                self.dates += 1;
                let date = format!(
                    "{}-{:02}-{:02}",
                    1901 + n / 336,
                    1 + n / 28 % 12,
                    1 + n % 28
                );
                if !taken.contains(&date) && !used.contains(&fold(&date)) {
                    return date;
                }
            }
        }
        let mut parts: Vec<(Vec<char>, Vec<char>)> = self
            .forward
            .iter()
            .filter(|(_, p)| !p.starts_with("comment "))
            .map(|(o, p)| (fold(o), fold(p)))
            .filter(|(o, _)| o.len() >= 2 && o.len() < key.len())
            .collect();
        // Longer parts last, so they win where two overlap.
        parts.sort_by_key(|(o, _)| o.len());
        for attempt in 0_u32.. {
            let mut base: Vec<char> = key.iter().map(|&c| self.stand_in(c)).collect();
            for (part, stand) in &parts {
                for at in position(&key, part) {
                    base[at..at + part.len()].copy_from_slice(stand);
                }
            }
            // A short text can run out of stand-ins: then it grows.
            for _ in 0..attempt / 200 {
                base.push(self.stand_in('x'));
            }
            let text: String = base.iter().collect();
            // No containment the originals do not have.
            let invents = attempt < 100
                && self.forward.iter().any(|(o, p)| {
                    let (o, p) = (fold(o), fold(p));
                    (p.len() >= 3
                        && !position(&base, &p).is_empty()
                        && position(&key, &o).is_empty())
                        || (base.len() >= 3
                            && !position(&p, &base).is_empty()
                            && position(&o, &key).is_empty())
                });
            if !invents && !taken.contains(&text) && !used.contains(&base) {
                return cased(&base, original);
            }
        }
        unreachable!("the attempts have no end")
    }

    /// Placeholder to original.
    pub fn reverse(&self) -> BTreeMap<&str, &str> {
        self.forward
            .iter()
            .map(|(o, p)| (p.as_str(), o.as_str()))
            .collect()
    }

    /// Pairs where one original contains another and the placeholders do not.
    pub fn lost_containments(&self) -> usize {
        let text: Vec<_> = self
            .forward
            .iter()
            .filter(|(o, p)| o.chars().count() >= 2 && !p.starts_with("comment "))
            .collect();
        text.iter()
            .map(|(a, pa)| {
                text.iter()
                    .filter(|(b, pb)| a != b && a.contains(b.as_str()) && !pa.contains(pb.as_str()))
                    .count()
            })
            .sum()
    }
}

fn is_day(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}
