// How the text of `[[..]]` and `![[..]]` is read: the one place in the front end (tasks #414, #415; FR-NAV-01,
// FR-NAV-04, FR-EDT-02, NFR-CMP-01; C-01; architecture.md §9.3, "Ruling (task #415)"). It follows the index's
// reading (crates/serat-parse/src/wikilinks.rs), and bench/compat/corpus/link-reading.json is the list both are
// checked against. Nothing here rewrites what is written. No imports, so that the preview renderer, the editor's
// parser and the completion can all use it.

export interface ParsedLink {
  /** What is named: the text before the `|`, trimmed, without the backslash of a `\|`. `resolve_links` takes it. */
  target: string;
  /** Note part, before any `#` or `^`, as the index stores it. Empty for `[[#Heading]]`. */
  note: string;
  /** `Heading`, `A#B` or `^id`; null when there is no subpath. */
  subpath: string | null;
  /** The text after the `|`, trimmed; null when there is none or it is empty. */
  display: string | null;
}

/**
 * Where the `]]` closing a link stands in `text`, searched from `from`, the first character inside it; -1 if there
 * is none, or if a `[` comes first (`[[a [[b]]` is a link to `b`). Stopping there also keeps the search linear.
 */
export function closeOfLink(text: string, from: number): number {
  for (let i = from; i + 1 < text.length; i++) {
    if (text[i] === "[") return -1;
    if (text[i] === "]" && text[i + 1] === "]") return i;
  }
  return -1;
}

/**
 * The inside of `text` where it is one link or embed and nothing else, as a value in a query's answer is; null
 * otherwise.
 */
export function wholeLink(text: string): string | null {
  const open = text.startsWith("![[") ? 3 : text.startsWith("[[") ? 2 : 0;
  if (!open || text.includes("\n")) return null;
  const close = closeOfLink(text, open);
  return close > open && close + 2 === text.length ? text.slice(open, close) : null;
}

/** Unicode `White_Space`, which is what the index trims; `String.trim` takes a byte order mark too. */
const SPACE = /\p{White_Space}/u;
function trimEnd(text: string): string {
  let end = text.length;
  while (end > 0 && SPACE.test(text[end - 1]!)) end -= 1;
  return text.slice(0, end);
}
function trim(text: string): string {
  let start = 0;
  while (start < text.length && SPACE.test(text[start]!)) start += 1;
  return trimEnd(text.slice(start));
}

/** Reads the text between the brackets. */
export function readLink(inner: string): ParsedLink {
  const text = inner.includes("\r") ? inner.replace(/\r\n?/g, "\n") : inner;
  const bar = text.indexOf("|");
  let named = bar >= 0 ? text.slice(0, bar) : text;
  // A table cell writes the pipe as `\|`, and that backslash is no part of the name, in a table or out of one.
  if (bar >= 0 && named.endsWith("\\")) named = named.slice(0, -1);
  const display = bar >= 0 ? trim(text.slice(bar + 1)) || null : null;
  const target = trim(named);
  const hash = target.indexOf("#");
  if (hash >= 0) return { target, note: trimEnd(target.slice(0, hash)), subpath: target.slice(hash + 1), display };
  // Without a `#`, the first `^` starts a block id.
  const caret = target.indexOf("^");
  if (caret >= 0) return { target, note: trimEnd(target.slice(0, caret)), subpath: target.slice(caret), display };
  return { target, note: target, subpath: null, display };
}
