//! No tag or link is read from code in a footnote (#409; NFR-CMP-01, FR-NAV-04,
//! FR-STR-04). Obsidian indexes nothing inside code.

use serat_core::{NoteParser, VaultPath};
use serat_parse::CommonMarkParser;

fn linked(text: &str) -> Vec<String> {
    CommonMarkParser
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
        .links
        .into_iter()
        .map(|link| link.target.note)
        .collect()
}

#[test]
fn code_in_a_footnote_holds_no_tag_or_link() {
    for text in [
        // Nothing refers to it.
        "[^1]: see `#in`\n",
        "a[^1]\n\n[^1]: see `#in`\n",
        "[^1]: see `#in`\n\nb[^1]\n",
        "[^1]: see `[[in]]` `![[in]]`\n",
        "[^1]:\n    ```\n    #in [[in]]\n    ```\n",
        "a[^1]\n\n[^1]: one\n    two `#in`\n",
        "a[^1]\n\n[^1]: one\n\n    two `#in`\n",
        "a[^1]\r\n\r\n[^1]: x\r\n    `a\r\n    #in` y\r\n",
        "a[^1]\n\n> [^1]: see `#in`\n",
        "- [^1]: see `#in`\n",
        "[^1]: `a` `#in`\n[^1]: `#in`\n",
        "[^1]: [r]: /u\n    [r] `#in`\n",
        "a[^1]\n\n[^1]: | a |\n    |---|\n    | `#in` |\n",
    ] {
        assert_eq!(linked(text), Vec::<String>::new(), "{text:?}");
    }
}

#[test]
fn a_footnotes_own_text_is_read_as_before() {
    for text in [
        "[^1]: `#in` #out [[also]]\n",
        "a[^1]\n\n[^1]: `#in` #out [[also]]\n",
    ] {
        assert_eq!(linked(text), ["out", "also"], "{text:?}");
    }
}
