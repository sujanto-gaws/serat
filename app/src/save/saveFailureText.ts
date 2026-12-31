// Copy of the not-saved line (docs/03-design/ui/screens/editor.md, "The not-saved line"; FR-EDT-01,
// NFR-REL-01). The words are the spec's, verbatim.

/** Said once per failure episode. */
export const NOT_SAVED_SAID = "Not saved. The status bar says why.";

/** A loss line around the note's name, which the panel and the strip isolate in a `<bdi>`. */
export const LOST_BEFORE = "last changes lost: ";
export const LOST_AFTER = " was not saved before its vault closed";

/** `name` is the path already escaped by the file-name rule. */
export const lostLine = (name: string): string => `${LOST_BEFORE}${name}${LOST_AFTER}`;
