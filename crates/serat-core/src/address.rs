//! Where a Markdown address leads in the vault (`![alt](address)`; architecture §9.3;
//! FR-EDT-02, NFR-SEC-06, NFR-CMP-01; task #459, and #437's rule for files).
//!
//! Pure: the address is only turned into paths to compare with the paths the index has.
//! Nothing here is opened, and no answer names a place outside the vault.

/// What an address, as the Markdown reader hands it on, asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    /// It has a scheme or starts with `//`. Nothing of the vault is looked for.
    Outside,
    /// It names no file of the vault: empty, a folder, or above the top.
    Nothing,
    /// Paths of the vault to look for.
    Places(Places),
}

/// The places, `near` before `plain`; at least one is there. Each is tried as written and
/// with `.md` added, capitals apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// From the note's folder, or the only place the address allows. By path only.
    pub near: Option<String>,
    /// As a wikilink is looked for, from the top of the vault.
    pub plain: Option<String>,
    /// Whether `plain` is looked for among file names too: the address has no `/`.
    pub by_name: bool,
    /// The decoded text after the first `#`.
    pub fragment: Option<String>,
}

/// Read the `address` written in the note at `note`, a vault path. `<…>`, a title,
/// backslash escapes and entities are Markdown, and already removed.
#[must_use]
pub fn read_address(note: &str, address: &str) -> Address {
    if outside(address) {
        return Address::Outside;
    }
    let (path, fragment) = match address.split_once('#') {
        Some((path, fragment)) => (path, Some(decode(fragment))),
        None => (address, None),
    };
    let path = decode(path);
    let last = path.rsplit('/').next().unwrap_or(&path);
    if matches!(last, "" | "." | "..") || path.contains("//") {
        return Address::Nothing;
    }
    let folder = note.rsplit_once('/').map_or("", |(folder, _)| folder);
    let (near, plain) = if path.starts_with("./") || path.starts_with("../") {
        (walk(folder, &path), None)
    } else if let Some(from_top) = path.strip_prefix('/') {
        (walk("", from_top), None)
    } else {
        (walk(folder, &path), walk("", &path))
    };
    if near.is_none() && plain.is_none() {
        return Address::Nothing;
    }
    Address::Places(Places {
        near,
        plain,
        by_name: !path.contains('/'),
        fragment,
    })
}

/// Starts with `//` or with a scheme: a letter, then letters, digits, `+`, `-`, `.`,
/// then `:`. Asked before decoding.
fn outside(address: &str) -> bool {
    if address.starts_with("//") {
        return true;
    }
    address.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// `path` from `folder`, or `None` if it goes above the top on the way.
fn walk(folder: &str, path: &str) -> Option<String> {
    let mut at: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "." => {}
            ".." => {
                at.pop()?;
            }
            _ => at.push(part),
        }
    }
    (!at.is_empty()).then(|| at.join("/"))
}

/// `%XX` decoded once, a character at a time. Where the digits are not hex, or the bytes
/// are not UTF-8, the text stays as written.
fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some((character, taken)) = escaped_char(rest.as_bytes()) {
            out.push(character);
            rest = &rest[taken..];
        } else {
            out.push('%');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// The character the escapes at the start of `text` spell, and how many bytes of `text`
/// they take.
fn escaped_char(text: &[u8]) -> Option<(char, usize)> {
    let mut bytes = [0u8; 4];
    for length in 1..=4 {
        let escape = text.get((length - 1) * 3..length * 3)?;
        let [b'%', high, low] = *escape else {
            return None;
        };
        let digit = |d: u8| char::from(d).to_digit(16);
        bytes[length - 1] = u8::try_from(digit(high)? * 16 + digit(low)?).ok()?;
        if let Ok(text) = std::str::from_utf8(&bytes[..length]) {
            return text.chars().next().map(|c| (c, length * 3));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(note: &str, address: &str) -> Places {
        match read_address(note, address) {
            Address::Places(places) => places,
            other => panic!("{address}: {other:?}"),
        }
    }

    fn pair(note: &str, address: &str) -> (Option<String>, Option<String>) {
        let places = places(note, address);
        (places.near, places.plain)
    }

    fn some(path: &str) -> Option<String> {
        Some(path.to_owned())
    }

    #[test]
    fn a_name_is_looked_for_from_the_folder_and_then_as_a_link_is() {
        assert_eq!(
            pair("p/q/n.md", "a.png"),
            (some("p/q/a.png"), some("a.png"))
        );
        assert!(places("p/q/n.md", "a.png").by_name);
        assert_eq!(pair("n.md", "a.png"), (some("a.png"), some("a.png")));
        assert_eq!(
            pair("p/q/n.md", "i/a.png"),
            (some("p/q/i/a.png"), some("i/a.png"))
        );
        // A `/` as written keeps the name lookup off, though the path ends up short.
        assert_eq!(
            pair("p/n.md", "i/../a.png"),
            (some("p/a.png"), some("a.png"))
        );
        assert!(!places("p/n.md", "i/../a.png").by_name);
    }

    #[test]
    fn a_stated_place_is_the_only_one_and_nothing_goes_above_the_top() {
        assert_eq!(pair("p/q/n.md", "./a.png"), (some("p/q/a.png"), None));
        assert_eq!(pair("p/q/n.md", "../i/a.png"), (some("p/i/a.png"), None));
        assert_eq!(pair("p/q/n.md", "/i/a.png"), (some("i/a.png"), None));
        for address in ["../../../a.png", "/../a.png", "..%2F..%2F..%2Fa.png"] {
            assert_eq!(
                read_address("p/q/n.md", address),
                Address::Nothing,
                "{address}"
            );
        }
        // From the folder it stays inside; from the top it does not.
        assert_eq!(pair("p/n.md", "x/../../a.png"), (some("a.png"), None));
    }

    #[test]
    fn folders_and_nothing_name_no_file() {
        for address in [
            "", "#x", "a/", "/", ".", "..", "a/.", "a/..", "a//b.png", "a%2F%2Fb",
        ] {
            assert_eq!(
                read_address("p/n.md", address),
                Address::Nothing,
                "{address}"
            );
        }
    }

    #[test]
    fn outside_is_told_before_decoding() {
        for address in [
            "https://x.org/a.png",
            "HTTP:a.png",
            "//x.org/a.png",
            "data:image/png;base64,AA",
            "file:///a.png",
            "C:/a.png",
            "serat-asset://localhost/a.png",
            "web+x.1-a:b",
            "mailto:a@b",
        ] {
            assert_eq!(read_address("n.md", address), Address::Outside, "{address}");
        }
        for address in [
            "logo@2x.png",
            "www.x.png",
            "1:a.png",
            "a/b:c.png",
            "%68ttp:a.png",
            ":a",
        ] {
            assert_ne!(read_address("n.md", address), Address::Outside, "{address}");
        }
    }

    #[test]
    fn escapes_are_decoded_once_and_what_cannot_be_stays() {
        for (written, read) in [
            ("my%20pic.png", "my pic.png"),
            ("%C3%A9.png", "é.png"),
            ("%F0%9F%90%8D.png", "\u{1F40D}.png"),
            ("100%.png", "100%.png"),
            ("%zz%2", "%zz%2"),
            ("%C3.png", "%C3.png"),
            ("%C3%28", "%C3("),
            ("%FF%20", "%FF "),
            ("a%2520b.png", "a%20b.png"),
            ("C%231.png", "C#1.png"),
            (" a?b\\c.png ", " a?b\\c.png "),
            ("é%", "é%"),
        ] {
            assert_eq!(
                places("n.md", written).plain.as_deref(),
                Some(read),
                "{written}"
            );
        }
    }

    #[test]
    fn the_first_hash_cuts_and_an_escaped_one_does_not() {
        let cut = places("n.md", "a.png#x%20y#z");
        assert_eq!(cut.plain, some("a.png"));
        assert_eq!(cut.fragment, some("x y#z"));
        assert_eq!(places("n.md", "a.png").fragment, None);
    }
}
