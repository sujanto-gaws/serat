//! Tokens with byte ranges. The longest match wins (sq.ebnf).

use serat_core::ByteRange;

use crate::diag::{Code, Diagnostic};

/// One token.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tok {
    /// A bare name that is not a keyword.
    Name,
    /// A backquoted name, without the quotes.
    Quoted(String),
    /// A lower-case keyword.
    Keyword(&'static str),
    /// A string literal, unescaped.
    Str(String),
    /// `integer [ . integer ]`.
    Number(f64),
    /// `YYYY-MM-DD`; whether the day exists is the parser's question.
    Date,
    /// Count and unit: `d`, `w`, `mo` or `y`.
    Duration(u32, &'static str),
    /// `#tag`, without the `#`.
    Tag(String),
    /// `[[target]]`, the inside.
    Link(String),
    /// Punctuation.
    Punct(&'static str),
    /// The end of the text.
    End,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub tok: Tok,
    pub span: ByteRange,
}

const KEYWORDS: [&str; 18] = [
    "from", "where", "let", "select", "sort", "group", "by", "as", "and", "or", "not", "has", "in",
    "asc", "desc", "limit", "true", "false",
];

const PUNCT: [&str; 16] = [
    "!=", "<=", ">=", "(", ")", ",", ".", ":", "[", "]", "=", "<", ">", "+", "-", "*",
];

fn name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn err(start: usize, end: usize, message: &str) -> Diagnostic {
    Diagnostic::new(Code::LexError, ByteRange::new(start, end), message)
}

/// Every token of `text`, ending in [`Tok::End`].
pub(crate) fn lex(text: &str) -> Result<Vec<Token>, Diagnostic> {
    let bytes = text.as_bytes();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let start = i;
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && at(i + 1) == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let tok = if name_start(b) {
            i += 1;
            while name_char(at(i)) || (at(i) == b'-' && name_char(at(i + 1))) {
                i += 1;
            }
            let word = &text[start..i];
            match KEYWORDS.iter().chain(&["this"]).find(|k| **k == word) {
                Some(k) => Tok::Keyword(k),
                None => Tok::Name,
            }
        } else if b.is_ascii_digit() {
            number(text, &mut i)?
        } else if b == b'"' {
            string(text, &mut i)?
        } else if b == b'`' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'`' && bytes[i] != b'\n' {
                i += 1;
            }
            if at(i) != b'`' || i == start + 1 {
                return Err(err(start, start + 1, "unterminated or empty name"));
            }
            i += 1;
            Tok::Quoted(text[start + 1..i - 1].to_owned())
        } else if b == b'#' {
            i += 1;
            for c in text[i..].chars() {
                if c.is_alphanumeric() || matches!(c, '_' | '-' | '/') {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            if i == start + 1 {
                return Err(err(start, i, "a tag needs a name"));
            }
            Tok::Tag(text[start + 1..i].to_owned())
        } else if let Some(end) = link_end(bytes, i) {
            i = end;
            Tok::Link(text[start + 2..end - 2].to_owned())
        } else if let Some(p) = PUNCT
            .iter()
            .chain(&["/"])
            .find(|p| bytes[i..].starts_with(p.as_bytes()))
        {
            i += p.len();
            Tok::Punct(p)
        } else {
            let len = text[i..].chars().next().map_or(1, char::len_utf8);
            return Err(err(i, i + len, "no token starts here"));
        };
        out.push(Token {
            tok,
            span: ByteRange::new(start, i),
        });
    }
    out.push(Token {
        tok: Tok::End,
        span: ByteRange::empty_at(bytes.len()),
    });
    Ok(out)
}

/// The end of a `[[link]]` starting at `i`, if one does.
fn link_end(bytes: &[u8], i: usize) -> Option<usize> {
    if !bytes[i..].starts_with(b"[[") {
        return None;
    }
    let inner = bytes[i + 2..]
        .iter()
        .position(|&c| matches!(c, b'[' | b']' | b'\n'))?;
    (inner > 0 && bytes[i + 2 + inner..].starts_with(b"]]")).then_some(i + 2 + inner + 2)
}

fn digits(bytes: &[u8], from: usize) -> usize {
    bytes[from.min(bytes.len())..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count()
}

fn number(text: &str, i: &mut usize) -> Result<Tok, Diagnostic> {
    let bytes = text.as_bytes();
    let start = *i;
    let at = |k: usize| bytes.get(k).copied().unwrap_or(0);
    let whole = digits(bytes, start);
    if whole == 4
        && at(start + 4) == b'-'
        && digits(bytes, start + 5) == 2
        && at(start + 7) == b'-'
        && digits(bytes, start + 8) == 2
    {
        *i = start + 10;
        return Ok(Tok::Date);
    }
    *i += whole;
    let unit = ["mo", "d", "w", "y"]
        .into_iter()
        .find(|u| bytes[*i..].starts_with(u.as_bytes()) && !name_char(at(*i + u.len())));
    if let Some(unit) = unit {
        let count = text[start..*i]
            .parse()
            .ok()
            .filter(|n| *n <= 1_000_000)
            .ok_or_else(|| err(start, *i + unit.len(), "the duration is too long"))?;
        *i += unit.len();
        return Ok(Tok::Duration(count, unit));
    }
    if at(*i) == b'.' && at(*i + 1).is_ascii_digit() {
        *i += 1;
        *i += digits(bytes, *i);
    }
    text[start..*i]
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .map(Tok::Number)
        .ok_or_else(|| err(start, *i, "the number is too large"))
}

fn string(text: &str, i: &mut usize) -> Result<Tok, Diagnostic> {
    let start = *i;
    let mut value = String::new();
    let mut chars = text[start + 1..].char_indices();
    while let Some((offset, c)) = chars.next() {
        match c {
            '"' => {
                *i = start + 1 + offset + 1;
                return Ok(Tok::Str(value));
            }
            '\n' => break,
            '\\' => match chars.next() {
                Some((_, e @ ('"' | '\\'))) => value.push(e),
                _ => {
                    let at = start + 1 + offset;
                    return Err(err(at, at + 1, "only \\\" and \\\\ are escapes"));
                }
            },
            // SQLite reads a bound string up to its end, but a NUL has no place in a note.
            '\0' => {
                return Err(err(
                    start + 1 + offset,
                    start + 2 + offset,
                    "a NUL character",
                ));
            }
            other => value.push(other),
        }
    }
    Err(err(start, start + 1, "unterminated string"))
}
