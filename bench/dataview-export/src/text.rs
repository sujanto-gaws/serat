//! Reading a text file whatever Windows tools wrote it, and the forms in which a
//! name can be written in it.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// UTF-8, or UTF-16 with a byte order mark. Anything else is refused: a leak
/// check that cannot read a file must not pass it.
pub fn decode(bytes: &[u8]) -> Result<String, String> {
    let other = || "not UTF-8 or UTF-16 text; save it as UTF-8".to_owned();
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        if !rest.len().is_multiple_of(2) {
            return Err(other());
        }
        let units = rest.chunks_exact(2).map(|c| unit([c[0], c[1]]));
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| other())
    };
    let text = match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes)?,
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes)?,
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8(rest.to_vec()).map_err(|_| other())?,
        _ => String::from_utf8(bytes.to_vec()).map_err(|_| other())?,
    };
    // UTF-16 without a mark reads as UTF-8 full of zeros.
    if text.contains('\0') {
        return Err(other());
    }
    Ok(text)
}

/// The form the leak check compares: compatibility forms (full-width letters,
/// ligatures) taken apart, accents and zero-width characters dropped, lower case,
/// one space for any white space.
pub fn fold(text: &str) -> String {
    let plain: String = text
        .nfkd()
        .collect::<String>()
        .to_lowercase()
        .nfd()
        .filter(|&c| {
            !is_combining_mark(c)
                && !matches!(
                    c,
                    '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'
                )
        })
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn hex(text: &str, len: usize) -> Option<u32> {
    let digits = text.get(..len)?;
    digits
        .bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| u32::from_str_radix(digits, 16).ok())?
}

/// The character an HTML entity stands for. An accented letter gives its plain
/// letter, which is what the check compares.
fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code);
    }
    let named = [
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("apos", '\''),
        ("nbsp", ' '),
        ("szlig", 'ß'),
        ("aelig", 'æ'),
        ("AElig", 'Æ'),
        ("oslash", 'ø'),
        ("Oslash", 'Ø'),
    ];
    if let Some((_, c)) = named.iter().find(|(n, _)| *n == name) {
        return Some(*c);
    }
    let mut chars = name.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    [
        "uml", "acute", "grave", "circ", "tilde", "cedil", "ring", "caron",
    ]
    .contains(&chars.as_str())
    .then_some(letter)
}

/// `text` with percent, `\u` and HTML entity escapes undone.
pub fn unescape(text: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let rest = &text[i..];
        let mut push = |c: char| out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        if c == '%'
            && let Some(byte) = hex(&rest[1..], 2)
        {
            out.push(u8::try_from(byte).unwrap_or(b'%'));
            i += 3;
        } else if let Some(unit) = rest.strip_prefix("\\u").and_then(|r| hex(r, 4)) {
            let low = rest
                .get(6..)
                .and_then(|r| r.strip_prefix("\\u"))
                .and_then(|r| hex(r, 4))
                .filter(|l| (0xdc00..0xe000).contains(l));
            match low {
                Some(low) if (0xd800..0xdc00).contains(&unit) => {
                    let code = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                    push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    i += 12;
                }
                _ => {
                    push(char::from_u32(unit).unwrap_or('\u{fffd}'));
                    i += 6;
                }
            }
        } else if c == '&'
            && let Some((decoded, len)) = rest[1..]
                .find(';')
                .filter(|&end| end <= 8)
                .and_then(|end| Some((entity(&rest[1..=end])?, end + 2)))
        {
            push(decoded);
            i += len;
        } else {
            push(c);
            i += c.len_utf8();
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
