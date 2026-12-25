//! The one definition of what a literal's kind is (ADR-0021 decision 4 and
//! Amendment 1 §3).
//!
//! serat-parse infers with these functions and serat-index re-coerces with them, so
//! a rebuild and an un-declaration cannot disagree about the same literal. Each
//! takes a literal with any quotes already removed.

use serde::{Deserialize, Serialize};

use crate::field::FieldValue;

/// The kind of one value: what a type note can declare for it, and what `lit_kind`
/// records as inferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalarKind {
    /// `text`.
    Text,
    /// `number`.
    Number,
    /// `date`.
    Date,
    /// `boolean`.
    Boolean,
}

impl ScalarKind {
    /// From the word a type note uses.
    #[must_use]
    pub fn from_declared(word: &str) -> Option<Self> {
        match word {
            "text" => Some(Self::Text),
            "number" => Some(Self::Number),
            "date" => Some(Self::Date),
            "boolean" => Some(Self::Boolean),
            _ => None,
        }
    }

    /// The word a type note uses.
    #[must_use]
    pub const fn declared(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "number",
            Self::Date => "date",
            Self::Boolean => "boolean",
        }
    }
}

/// The typed columns of one value. All empty for text, and for a literal the kind does
/// not accept.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Typed {
    /// `val_num`.
    pub num: Option<f64>,
    /// `val_date`.
    pub date: Option<String>,
    /// `val_bool`.
    pub boolean: Option<bool>,
}

/// Coerce a literal to a kind. This is the whole of coercion and of un-declaring.
#[must_use]
pub fn typed(kind: ScalarKind, literal: &str) -> Typed {
    let mut out = Typed::default();
    match kind {
        ScalarKind::Text => {}
        ScalarKind::Number => out.num = number(literal),
        ScalarKind::Date => out.date = date(literal),
        ScalarKind::Boolean => out.boolean = boolean(literal),
    }
    out
}

/// Whether `literal` is a value of `kind`. Everything is text.
#[must_use]
pub fn accepts(kind: ScalarKind, literal: &str) -> bool {
    kind == ScalarKind::Text || typed(kind, literal) != Typed::default()
}

/// `true` or `false`, any case.
#[must_use]
pub fn boolean(literal: &str) -> Option<bool> {
    if literal.eq_ignore_ascii_case("true") {
        Some(true)
    } else if literal.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// A finite decimal: `nan`, `inf` and anything that overflows to them are refused.
#[must_use]
pub fn number(literal: &str) -> Option<f64> {
    literal.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// A real calendar date `YYYY-MM-DD`, optionally followed by `T` or a space and
/// `HH:MM[:SS[.fff]]`, returned in the `T` form that `val_date` holds. A UTC offset
/// or `Z` is refused, because `val_date` relies on lexical order.
#[must_use]
pub fn date(literal: &str) -> Option<String> {
    let bytes = literal.as_bytes();
    let two = |at: usize, max: u32| -> Option<u32> {
        let (a, b) = (*bytes.get(at)?, *bytes.get(at + 1)?);
        if !(a.is_ascii_digit() && b.is_ascii_digit()) {
            return None;
        }
        let n = u32::from(a - b'0') * 10 + u32::from(b - b'0');
        (n <= max).then_some(n)
    };
    let byte = |at: usize, want: u8| (bytes.get(at) == Some(&want)).then_some(());

    let year = two(0, 99)? * 100 + two(2, 99)?;
    byte(4, b'-')?;
    let month = two(5, 12)?;
    byte(7, b'-')?;
    let day = two(8, 31)?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => return None,
    };
    if day == 0 || day > days {
        return None;
    }
    if bytes.len() == 10 {
        return Some(literal.to_owned());
    }

    if !matches!(bytes[10], b'T' | b' ') {
        return None;
    }
    two(11, 23)?;
    byte(13, b':')?;
    two(14, 59)?;
    let mut end = 16;
    if bytes.len() > end {
        byte(16, b':')?;
        two(17, 59)?;
        end = 19;
        if bytes.len() > end {
            byte(19, b'.')?;
            let fraction = bytes.get(20..)?;
            if fraction.len() != 3 || !fraction.iter().all(u8::is_ascii_digit) {
                return None;
            }
            end = 23;
        }
    }
    (bytes.len() == end).then(|| format!("{}T{}", &literal[..10], &literal[11..]))
}

/// The kind of an undeclared literal: boolean, number, date, in that order, else text.
#[must_use]
pub fn infer(literal: &str) -> FieldValue {
    if let Some(flag) = boolean(literal) {
        FieldValue::Bool(flag)
    } else if let Some(n) = number(literal) {
        FieldValue::Num(n)
    } else if let Some(d) = date(literal) {
        FieldValue::Date(d)
    } else {
        FieldValue::Text(literal.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_real_and_stored_with_a_t() {
        for (literal, stored) in [
            ("2026-01-09", "2026-01-09"),
            ("2024-02-29", "2024-02-29"),
            ("2026-01-09 10:05", "2026-01-09T10:05"),
            ("2026-01-09T10:05:59", "2026-01-09T10:05:59"),
            ("2026-01-09 10:05:59.123", "2026-01-09T10:05:59.123"),
        ] {
            assert_eq!(date(literal).as_deref(), Some(stored), "{literal}");
        }
        for literal in [
            "2026-02-29",
            "1900-02-29",
            "9999-99-99",
            "2026-00-01",
            "2026-01-00",
            "2026-04-31",
            "2026-01-01 was busy",
            "2026-01-01T10",
            "2026-01-01T24:00",
            "2026-01-01T10:60",
            "2026-01-01T10:00:60",
            "2026-01-01T10:00Z",
            "2026-01-01T10:00+01:00",
            "2026-01-01T10:00:00.1234",
            "2026-1-01",
            "２０２６-01-01",
            "2026-01-0é",
            "",
        ] {
            assert_eq!(date(literal), None, "{literal}");
        }
    }

    #[test]
    fn numbers_are_finite() {
        assert_eq!(number("007"), Some(7.0));
        assert_eq!(number("-3.5"), Some(-3.5));
        for literal in ["nan", "NaN", "inf", "-infinity", "1e999", "1,5", "0x10", ""] {
            assert_eq!(number(literal), None, "{literal}");
        }
    }

    #[test]
    fn inference_uses_the_three_functions_in_order() {
        assert_eq!(infer("TRUE"), FieldValue::Bool(true));
        assert_eq!(infer("3"), FieldValue::Num(3.0));
        assert_eq!(infer("nan"), FieldValue::Text("nan".to_owned()));
        assert_eq!(
            infer("9999-99-99"),
            FieldValue::Text("9999-99-99".to_owned())
        );
    }
}
