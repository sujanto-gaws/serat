// Where a switcher heading result lands in the editor (FR-NAV-01, heading mode).
// `HeadingRef.byte_start` is a byte offset into the file as it was indexed, and
// "the note may have changed" since (contracts/ipc.rs). The index stores heading
// text as plain text (`## **Open** risks` is "Open risks"), so the offset is
// trusted when the line there is ANY heading (ATX, or a setext title whose next
// line is an underline); only when it is not is the note searched for a heading
// whose plain text matches, else it opens at the start.
// The offset is raw-file based (CRLF counts two) and the editor document is
// LF-normalised, so it goes through `rawIndexToDocOffset` like `locateBlock`.

import type { SyntaxNode } from "@lezer/common";

import { closeOfLink, readLink } from "@/editor/linkText";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { byteToUtf16Index, frontmatterSpan, rawIndexToDocOffset } from "@/panes/locate";

const ATX = /^ {0,3}#{1,6}(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$/;
const SETEXT_UNDERLINE = /^ {0,3}(?:=+|-+)[ \t]*$/;

/** Each link as its display text, or else what it names. */
function linksAsShown(text: string): string {
  let shown = "";
  let done = 0;
  for (let open = text.indexOf("[["); open >= 0; open = text.indexOf("[[", Math.max(done, open + 1))) {
    const close = closeOfLink(text, open + 2);
    if (close <= open + 2) continue;
    const link = readLink(text.slice(open + 2, close));
    shown += text.slice(done, open) + (link.display ?? link.target);
    done = close + 2;
  }
  return shown + text.slice(done);
}

/** Heading text with inline markup reduced to plain text, as the index stores it. */
export function plainHeadingText(text: string): string {
  return linksAsShown(text)
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/(\*\*|__|\*|~~|`)/g, "") // emphasis/code delimiters
    .replace(/(^|[^\w])_+|_+(?=[^\w]|$)/g, "$1") // single `_` emphasis at word edges; snake_case stays
    .replace(/\s+/g, " ")
    .trim();
}

/** The heading text of `line`, given the line after it (for setext); null when it is no heading. */
function headingOf(line: string, next: string | undefined): string | null {
  const l = line.replace(/\r$/, "");
  const atx = ATX.exec(l);
  if (atx) return plainHeadingText(atx[1] ?? "");
  if (l.trim() !== "" && next !== undefined && SETEXT_UNDERLINE.test(next.replace(/\r$/, ""))) return plainHeadingText(l);
  return null;
}

interface Line {
  start: number;
  text: string;
}

/** Index of the first line of `raw` after its properties block (0 when there is none). */
function bodyStart(raw: string, lines: Line[]): number {
  const body = frontmatterSpan(raw)?.body ?? 0;
  const first = lines.findIndex((l) => l.start >= body);
  return first < 0 ? lines.length : first;
}

function linesOf(raw: string): Line[] {
  const lines: Line[] = [];
  let at = 0;
  for (;;) {
    const end = raw.indexOf("\n", at);
    const text = raw.slice(at, end < 0 ? raw.length : end);
    // A byte order mark is no part of the first line: `# Title` behind one is a heading.
    lines.push({ start: at, text: at === 0 ? text.replace(/^\uFEFF/, "") : text });
    if (end < 0) return lines;
    at = end + 1;
  }
}

/** Editor-document offset (UTF-16, LF) of the heading `text`, near `byteStart` in `raw`. */
export function headingDocOffset(raw: string, byteStart: number, text: string): number {
  const lines = linesOf(raw);
  const index = byteToUtf16Index(raw, byteStart);
  const at = lines.findIndex((l, i) => index >= l.start && (i === lines.length - 1 || index < lines[i + 1].start));
  const first = bodyStart(raw, lines);
  if (at >= first && headingOf(lines[at].text, lines[at + 1]?.text) !== null) return rawIndexToDocOffset(raw, lines[at].start);
  const want = plainHeadingText(text);
  for (let i = first; i < lines.length; i++) {
    if (headingOf(lines[i].text, lines[i + 1]?.text) === want) return rawIndexToDocOffset(raw, lines[i].start);
  }
  return 0;
}

/** Editor-document offset of the heading a `#Heading` link names (the last part of `#A#B`), ASCII case
 * folded as targets are; null when the note has none, and for a `^block` subpath. */
export function headingOffsetByName(raw: string, subpath: string): number | null {
  if (subpath.startsWith("^")) return null;
  const fold = (text: string): string => text.replace(/[A-Z]/g, (c) => c.toLowerCase());
  const want = fold(plainHeadingText(subpath.split("#").pop() ?? ""));
  if (want === "") return null;
  const lines = linesOf(raw);
  let fence: string | null = null; // a `#` line inside a code fence is not a heading
  for (let i = bodyStart(raw, lines); i < lines.length; i++) {
    const mark = /^ {0,3}(`{3,}|~{3,})/.exec(lines[i].text)?.[1];
    if (fence !== null) {
      if (mark?.startsWith(fence)) fence = null;
      continue;
    }
    if (mark) {
      fence = mark;
      continue;
    }
    const heading = headingOf(lines[i].text, lines[i + 1]?.text);
    if (heading !== null && fold(heading) === want) return rawIndexToDocOffset(raw, lines[i].start);
  }
  return null;
}

/** Containers a block's first line can open with: quote and list markers, and a task's checkbox. */
const CONTAINERS = /^(?:[ \t]*(?:>|(?:[-*+]|\d+[.)])(?=[ \t])(?:[ \t]+\[.\])?))*[ \t]*$/;
const MARKS = new Set(["QuoteMark", "ListMark"]);
const LISTS = new Set(["BulletList", "OrderedList"]);
const parser = seratMarkdown().language.parser;

/** The block children of `node`, without the markers. */
function blocksOf(node: SyntaxNode): SyntaxNode[] {
  const out: SyntaxNode[] = [];
  for (let child = node.firstChild; child; child = child.nextSibling) if (!MARKS.has(child.type.name)) out.push(child);
  return out;
}

/** Editor-document offsets for a `#^id` subpath: `caret` is the line that carries the id, `top` the start of
 * the block it names (the block before, for an id on a line of its own). Null when the note has no such id.
 *
 * The index lists a note's ids (`note_anchors`) but not where they are, so they are read from the text. The
 * id grammar is the indexer's, `strip_block_ref` in serat-parse (ADR-0021, the trailing block reference): a
 * `^id` after a blank, at the END of a paragraph, table, list item's own content or whole quote, and never
 * in code. The blocks are Lezer's, so containers and fences end where Markdown says. It parses the whole
 * note: for following a link, not for the input path. */
export function blockOffsetsById(raw: string, subpath: string): { caret: number; top: number } | null {
  if (!subpath.startsWith("^")) return null;
  const id = subpath.slice(1);
  if (raw.startsWith("\uFEFF")) {
    // The parser takes the mark off before it reads; a space in its place would count as indentation.
    const found = blockOffsetsById(raw.slice(1), subpath);
    const past = (at: number): number => (at > 0 ? at + 1 : 0);
    return found && { caret: past(found.caret), top: past(found.top) };
  }
  let doc = raw.replace(/\r\n/g, "\n");
  const lines = linesOf(doc);
  const body = lines[bodyStart(doc, lines)]?.start ?? doc.length;
  doc = doc.slice(0, body).replace(/[^\n]/g, " ") + doc.slice(body); // frontmatter blanked, offsets kept
  const lineStart = (pos: number): number => doc.lastIndexOf("\n", pos - 1) + 1;

  /** The match, if the id ends `block`: its last leaf, when that is text. `outer` is what the id names. */
  const ending = (block: SyntaxNode, outer: SyntaxNode): { caret: number; top: number } | null => {
    let leaf = block;
    while (leaf.type.name === "Blockquote" || leaf.type.name === "ListItem" || LISTS.has(leaf.type.name)) {
      const last = blocksOf(leaf).pop();
      if (!last) return null;
      leaf = last;
    }
    if (!["Paragraph", "Task", "Table"].includes(leaf.type.name)) return null;
    const text = doc.slice(leaf.from, leaf.to).replace(leaf.type.name === "Table" ? /[\s|]+$/ : /\s+$/, "");
    if (!text.endsWith(`^${id}`)) return null;
    const at = leaf.from + text.length - id.length - 1;
    const before = doc.slice(lineStart(at), at);
    const alone = CONTAINERS.test(before);
    if (!alone && !/\s$/.test(before)) return null;
    let previous = alone && lineStart(at) <= leaf.from ? leaf.prevSibling : null;
    while (previous && MARKS.has(previous.type.name)) previous = previous.prevSibling;
    return { caret: lineStart(at), top: lineStart((previous ?? outer).from) };
  };

  /** Top-level blocks and, through lists, each item: the blocks the indexer gives a `block_ref`. */
  const search = (block: SyntaxNode): { caret: number; top: number } | null => {
    if (LISTS.has(block.type.name)) {
      for (const item of blocksOf(block)) {
        const parts = blocksOf(item);
        const own = parts.filter((part) => !LISTS.has(part.type.name)).pop();
        const found = own ? ending(own, item) : null;
        if (found) return found;
        for (const nested of parts.filter((part) => LISTS.has(part.type.name))) {
          const deeper = search(nested);
          if (deeper) return deeper;
        }
      }
      return null;
    }
    return ending(block, block);
  };

  if (id === "") return null;
  for (const block of blocksOf(parser.parse(doc).topNode)) {
    const found = search(block);
    if (found) return found;
  }
  return null;
}
