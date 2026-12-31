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
/// ligatures) taken apart, accents and zero-width characters dropped, letters such
/// as `ø` and `ß` written plain, lower case, one space for any white space.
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
        .fold(String::new(), |mut out, c| {
            // Letters that Unicode does not take apart.
            match c {
                'ø' => out.push('o'),
                'æ' => out.push_str("ae"),
                'œ' => out.push_str("oe"),
                'ß' => out.push_str("ss"),
                'ł' => out.push('l'),
                'đ' | 'ð' => out.push('d'),
                'þ' => out.push_str("th"),
                _ => out.push(c),
            }
            out
        });
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` in lower case with `ä ö ü å ø` written `ae oe ue aa oe`.
pub fn spelt(text: &str) -> String {
    let lower: String = text.to_lowercase().nfc().collect();
    lower
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('å', "aa")
        .replace('ø', "oe")
}

fn hex(text: &str, len: usize) -> Option<u32> {
    let digits = text.get(..len)?;
    digits
        .bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| u32::from_str_radix(digits, 16).ok())?
}

/// The text an HTML entity stands for.
fn entity(name: &str) -> Option<String> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).map(String::from);
    }
    let named = [
        ("amp", "&"),
        ("lt", "<"),
        ("gt", ">"),
        ("quot", "\""),
        ("apos", "'"),
        ("nbsp", " "),
        ("szlig", "ß"),
        ("aelig", "æ"),
        ("AElig", "Æ"),
        ("oslash", "ø"),
        ("Oslash", "Ø"),
    ];
    if let Some((_, text)) = named.iter().find(|(n, _)| *n == name) {
        return Some((*text).to_owned());
    }
    let mut chars = name.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    let mark = match chars.as_str() {
        "uml" => '\u{308}',
        "acute" => '\u{301}',
        "grave" => '\u{300}',
        "circ" => '\u{302}',
        "tilde" => '\u{303}',
        "cedil" => '\u{327}',
        "ring" => '\u{30a}',
        "caron" => '\u{30c}',
        _ => return None,
    };
    Some([letter, mark].iter().collect())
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
            decoded.chars().for_each(&mut push);
            i += len;
        } else {
            push(c);
            i += c.len_utf8();
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
