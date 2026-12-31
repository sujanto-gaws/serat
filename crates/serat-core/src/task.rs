//! Tasks.
//!
//! A task is a block, not a separate kind of object (architecture §10.4). Its due
//! date, estimate and owner are ordinary inline fields on the same block, so they
//! index, query and write back through exactly the same machinery as every other
//! field. This file adds only what a checkbox has that a list item does not.

use serde::{Deserialize, Serialize};

use crate::span::ByteRange;

/// One checkbox item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    /// The block this task is.
    pub block_ord: u32,
    /// Whether the box is ticked. `ix_tasks_open` is partial on `done = 0`, which is
    /// the only side anyone queries (architecture §4.4).
    pub done: bool,
    /// The character inside the brackets: `' '`, `'x'`, or one of the alternative
    /// states Obsidian users write (`/`, `-`, `>`). Preserved because rewriting
    /// someone's `[/]` as `[ ]` would be a change they did not ask for.
    pub marker: char,
    /// Task text with the checkbox and list marker removed.
    pub text: String,
    /// The whole task line.
    pub range: ByteRange,
    /// Just the character between the brackets. Toggling a task replaces exactly one
    /// byte, which is the smallest possible instance of ADR-0008. `None` if the parser
    /// could not tell where it is; otherwise [`Task::is_box`] holds there.
    pub marker_range: Option<ByteRange>,
}

impl Task {
    /// Whether `range` of `bytes` is the state character of a checkbox: `marker`,
    /// between `[` and `]`. A `:` after the `]` makes it the label of a reference
    /// definition, not a box.
    ///
    /// Whatever patches a box asks this of the bytes it is about to patch, and
    /// patches nothing if it does not hold (ADR-0008, C-04; #401).
    #[must_use]
    pub fn is_box(bytes: &[u8], range: ByteRange, marker: char) -> bool {
        let mut buffer = [0; 4];
        range.slice(bytes) == Some(marker.encode_utf8(&mut buffer).as_bytes())
            && range.start.checked_sub(1).and_then(|open| bytes.get(open)) == Some(&b'[')
            && bytes.get(range.end) == Some(&b']')
            && bytes.get(range.end + 1) != Some(&b':')
    }

    /// Whether a marker character counts as done.
    ///
    /// Only `x` and `X` are done. `/`, `-` and `>` are in-progress, cancelled and
    /// deferred by convention, and treating any of them as done would silently drop
    /// rows from every open-task query.
    #[must_use]
    pub const fn marker_is_done(marker: char) -> bool {
        matches!(marker, 'x' | 'X')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_is_its_character_between_brackets() {
        let is_box = |bytes: &str, start, end, marker| {
            Task::is_box(bytes.as_bytes(), ByteRange::new(start, end), marker)
        };
        assert!(is_box("- [ ] a", 3, 4, ' '));
        assert!(is_box("- [é] a", 3, 5, 'é'));
        assert!(is_box("[x]", 1, 2, 'x'));
        // Another character, no brackets, a definition's label, out of the text.
        assert!(!is_box("- [ ] a", 3, 4, 'x'));
        assert!(!is_box("- (x) a", 3, 4, 'x'));
        assert!(!is_box("x] a", 0, 1, 'x'));
        assert!(!is_box("- [x a", 3, 4, 'x'));
        assert!(!is_box("[x]: /u", 1, 2, 'x'));
        assert!(!is_box("[x", 5, 6, 'x'));
    }

    #[test]
    fn only_x_is_done() {
        assert!(Task::marker_is_done('x'));
        assert!(Task::marker_is_done('X'));
        for open in [' ', '/', '-', '>', '?'] {
            assert!(!Task::marker_is_done(open), "{open:?} counted as done");
        }
    }
}
