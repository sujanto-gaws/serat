// Which parts of a note are inline fields (#366; ADR-0021 Amendment 1 §1 and §2; FR-STR-04, FR-EDT-05). The grammar
// is the index's (crates/serat-parse/src/inline_fields.rs), read over the editor's own tree, and both are held to
// bench/compat/corpus/inline-fields.json. Only the lines asked for are read, each no longer than `MAX_LINE`.

import { syntaxTree } from "@codemirror/language";
import type { EditorState, Text } from "@codemirror/state";
import type { SyntaxNode } from "@lezer/common";

import { definitionsField, isLink } from "@/editor/linkDefinitions";

/** A longer line is not marked (inline-fields.md, "Nothing blocks a keystroke"); the index still reads it. */
export const MAX_LINE = 5000;

/** A field as it stands in the note, offsets in the document. `to` of the key includes `::`. */
export interface InlineField {
  key: string;
  keyFrom: number;
  keyTo: number;
  /** Equal to each other where the value is empty: the key is marked, and the index has no row. */
  valueFrom: number;
  valueTo: number;
  /** The brackets of the bracketed form. */
  brackets: [number, number] | null;
  /** The field belongs to a task, not to the note. */
  onTask: boolean;
}

const KEY = /^[A-Za-z_][A-Za-z0-9_-]*/;
const CODE = new Set(["InlineCode", "FencedCode", "CodeBlock", "HTMLBlock", "HTMLTag", "Comment", "CommentBlock", "ProcessingInstruction", "ProcessingInstructionBlock", "LinkReference"]);
const LINKS = new Set(["Autolink", "URL", "SeratWikiLink", "SeratEmbed"]);

type Span = [number, number];

/** What the scan has done, for the tests that hold it to less than the square of a line: places looked at in the
 * excluded spans, and lines read for a footnote's definition. */
export const scanSteps = { spans: 0, lines: 0 };

/** Spans in order and apart, so that a place is found by halving. */
function apart(spans: Span[]): Span[] {
  const out: Span[] = [];
  for (const [from, to] of spans.sort((a, b) => a[0] - b[0])) {
    const last = out[out.length - 1];
    if (last && from <= last[1]) last[1] = Math.max(last[1], to);
    else out.push([from, to]);
  }
  return out;
}

function inside(spans: Span[], at: number): boolean {
  let low = 0;
  let high = spans.length;
  while (low < high) {
    const mid = (low + high) >> 1;
    scanSteps.spans += 1;
    if (spans[mid]![1] <= at) low = mid + 1;
    else high = mid;
  }
  return low < spans.length && spans[low]![0] <= at;
}

/** The last line of the properties block, or 0: exactly `---` to exactly `---`, as the index reads it. */
export function propertiesEndLine(doc: Text): number {
  if (doc.lines < 2 || doc.line(1).text !== "---") return 0;
  const last = Math.min(doc.lines, 2000);
  for (let n = 2; n <= last; n += 1) if (doc.line(n).text === "---") return n;
  return 0;
}

/** The note's `type` as the index reads it: the top-level key, the last if repeated, without a trailing comment or
 * matching quotes. Null for none, and for a list. */
export function noteType(doc: Text): string | null {
  let type: string | null = null;
  for (let n = 2, end = propertiesEndLine(doc); n < end; n += 1) {
    const found = /^type[ \t]*:(?:[ \t]+(.*))?$/.exec(doc.line(n).text);
    if (!found) continue;
    const raw = (found[1] ?? "").trim();
    const quoted = /^(?:"([^"]*)"|'([^']*)')(?:[ \t]+#.*)?$/.exec(raw);
    const value = quoted ? (quoted[1] ?? quoted[2]!) : raw.startsWith("#") ? "" : raw.replace(/[ \t]#.*$/, "").trimEnd();
    type = value === "" || (!quoted && /^[{[|>&*]/.test(value)) ? null : value;
  }
  return type;
}

const FOOTNOTE = /^ {0,3}\[\^[^\]\s]+\]:[ \t]*\S/;
/** In a list item or a quote, only one that stands at the line's start ends it. */
const FOOTNOTE_AT_START = /^\[\^[^\]\s]+\]:[ \t]*\S/;
/** How far back a definition is looked for from a line that goes on from it. */
const FOOTNOTE_LINES = 100;

/**
 * Where in a top-level paragraph a footnote's definition holds from: at a line of it that is one, or at its start
 * where a definition just above runs on into it with no blank line. Null where none does. Only the lines from
 * `FOOTNOTE_LINES` above what is asked for, `[from, to]`, are read.
 */
function footnoteFrom(state: EditorState, block: SyntaxNode, from: number, to: number): number | null {
  const { doc } = state;
  const first = doc.lineAt(Math.max(block.from, from)).number;
  const start = Math.max(1, first - FOOTNOTE_LINES);
  let top = block;
  while (top.prevSibling && (top.prevSibling.name === "Paragraph" || top.prevSibling.name === "LinkReference")) {
    const above = doc.lineAt(top.prevSibling.to).number;
    if (doc.lineAt(top.from).number - above > 1 || above < start) break;
    top = top.prevSibling;
  }
  const pattern = block.parent?.name === "Document" ? FOOTNOTE : FOOTNOTE_AT_START;
  for (let n = Math.max(start, doc.lineAt(top.from).number), end = doc.lineAt(Math.min(block.to, to)).number; n <= end; n += 1) {
    scanSteps.lines += 1;
    if (pattern.test(doc.line(n).text)) return Math.max(block.from, doc.line(n).from);
  }
  return null;
}

/** What of `[from, to]` is code or raw HTML, and what is a link. */
function excluded(state: EditorState, from: number, to: number): { code: Span[]; links: Span[] } {
  const code: Span[] = [];
  const links: Span[] = [];
  const defined = state.field(definitionsField, false)?.counts;
  const slice = (a: number, b: number) => state.sliceDoc(a, b);
  syntaxTree(state).iterate({
    from,
    to,
    enter: (node) => {
      if (CODE.has(node.name)) code.push([node.from, node.to]);
      else if (LINKS.has(node.name)) links.push([node.from, node.to]);
      else if ((node.name === "Link" || node.name === "Image") && isLink(node.node, slice, (label) => !!defined?.has(label))) links.push([node.from, node.to]);
      // A footnote's definition is not indexed, whatever the parser makes of it.
      else if (node.name === "Paragraph" || node.name === "LinkReference") {
        const at = footnoteFrom(state, node.node, from, to);
        if (at !== null) code.push([at, node.to]);
      }
    },
  });
  return { code: apart(code), links: apart(links) };
}

/** An item the index takes as a task: any one character in the brackets (`relaxed_tasklist_matching`). */
const CHECKBOX = /^[ \t]*(?:[-*+]|\d+[.)])[ \t]+\[.\](?=[ \t<`*]|$)/;

/** Whether the innermost list item holding `at` is a checkbox item. */
export function onTask(state: EditorState, at: number): boolean {
  for (let node: SyntaxNode | null = syntaxTree(state).resolveInner(at, 1); node; node = node.parent) {
    if (node.name === "ListItem") {
      const mark = node.getChild("ListMark");
      return !!mark && CHECKBOX.test(state.sliceDoc(mark.from, Math.min(state.doc.lineAt(mark.from).to, mark.from + 40)));
    }
  }
  return false;
}

const escaped = (line: string, at: number): boolean => {
  let n = 0;
  while (at - n - 1 >= 0 && line[at - n - 1] === "\\") n += 1;
  return n % 2 === 1;
};

/** For each `[` or `(` of the line, the closer that balances it: one pass, brackets of the other kind being text. */
export function closers(line: string, isCode: (at: number) => boolean): Map<number, number> {
  const found = new Map<number, number>();
  const square: number[] = [];
  const round: number[] = [];
  for (let at = 0; at < line.length; at += 1) {
    const c = line[at];
    if (c !== "[" && c !== "]" && c !== "(" && c !== ")") continue;
    if (escaped(line, at) || isCode(at)) continue;
    const stack = c === "[" || c === "]" ? square : round;
    if (c === "[" || c === "(") stack.push(at);
    else if (stack.length) found.set(stack.pop()!, at);
  }
  return found;
}

/** Where a line field's key would start: after indentation and at most one list marker with its checkbox. */
export function afterMarker(line: string): number {
  const indent = /^\uFEFF?[ \t]*/.exec(line)![0].length;
  const marker = /^(?:[-*+]|\d+[.)])[ \t]+(?:\[.\](?=[ \t])[ \t]+)?/.exec(line.slice(indent));
  return indent + (marker ? marker[0].length : 0);
}

const trimmed = (line: string, from: number, to: number): [number, number] => {
  const raw = line.slice(from, to);
  const start = from + raw.length - raw.trimStart().length;
  return [start, start + raw.trim().length];
};

interface Found {
  start: number;
  key: string;
  keyAt: number;
  after: number;
  value: [number, number];
  close: number | null;
}

/** The fields of one line, offsets within it. A value may be empty here. */
export function lineFields(line: string, isCode: (at: number) => boolean, isLinked: (at: number) => boolean): Found[] {
  if (!line.includes("::")) return [];
  const blocked = (at: number) => isCode(at) || isLinked(at);
  const closed = closers(line, isCode);
  const found: Found[] = [];
  for (let at = 0; at < line.length; ) {
    const close = closed.get(at);
    const key = close === undefined || escaped(line, at) || blocked(at) ? null : KEY.exec(line.slice(at + 1))?.[0];
    if (close !== undefined && key && line.startsWith("::", at + 1 + key.length)) {
      const after = at + 1 + key.length + 2;
      found.push({ start: at, key, keyAt: at + 1, after, value: trimmed(line, after, close), close });
      at = close + 1;
    } else {
      at += 1;
    }
  }
  const keyAt = afterMarker(line);
  const key = KEY.exec(line.slice(keyAt))?.[0];
  if (key && line.startsWith("::", keyAt + key.length) && !blocked(keyAt)) {
    const after = keyAt + key.length + 2;
    // The value ends at the first bracketed field, else before a trailing block reference.
    const limit = found.find((field) => field.start >= after)?.start ?? line.trimEnd().replace(/[ \t]\^[A-Za-z0-9_-]+$/, "").length;
    found.unshift({ start: keyAt, key, keyAt, after, value: trimmed(line, after, Math.max(after, limit)), close: null });
  }
  return found;
}

/** The fields of the lines that `ranges` touch, the properties block left out, in order. */
export function fieldsIn(state: EditorState, ranges: ReadonlyArray<{ from: number; to: number }>): InlineField[] {
  const { doc } = state;
  const body = propertiesEndLine(doc);
  const out: InlineField[] = [];
  let next = body + 1;
  for (const range of ranges) {
    let tree: ReturnType<typeof excluded> | null = null;
    for (let n = Math.max(next, doc.lineAt(range.from).number), end = doc.lineAt(range.to).number; n <= end; n += 1) {
      const line = doc.line(n);
      next = n + 1;
      if (line.length > MAX_LINE || !line.text.includes("::")) continue;
      tree ??= excluded(state, range.from, range.to);
      const { code, links } = tree;
      let task: boolean | null = null; // the items of a line are one: found once
      for (const field of lineFields(line.text, (at) => inside(code, line.from + at), (at) => inside(links, line.from + at))) {
        out.push({
          key: field.key,
          keyFrom: line.from + field.keyAt,
          keyTo: line.from + field.after,
          valueFrom: line.from + field.value[0],
          valueTo: line.from + field.value[1],
          brackets: field.close === null ? null : [line.from + field.start, line.from + field.close],
          onTask: (task ??= onTask(state, line.from + field.keyAt)),
        });
      }
    }
  }
  return out;
}

/** Whether `at` stands in code, raw HTML, a link or the properties: no field begins there. */
export function noFieldAt(state: EditorState, at: number): boolean {
  const line = state.doc.lineAt(at);
  if (line.number <= propertiesEndLine(state.doc)) return true;
  const { code, links } = excluded(state, line.from, line.to);
  // A code span or link that the caret ends is not one it is in; a block that reaches here holds its own end.
  return inside(code, at) || inside(links, at) || endsAnOpenBlock(state, line, at);
}

const BLOCKS = new Set(["FencedCode", "CodeBlock", "HTMLBlock", "CommentBlock", "ProcessingInstructionBlock"]);

/** Whether `at` is the end of a block that what is typed there would go on: an unclosed fence or comment. A block
 * of raw HTML other than `pre`, `script`, `style` and `textarea` also goes on to a blank line that follows it. */
function endsAnOpenBlock(state: EditorState, line: { from: number; text: string }, at: number): boolean {
  const ancestor = (pos: number, wanted: (node: SyntaxNode) => boolean): boolean => {
    for (let node: SyntaxNode | null = syntaxTree(state).resolveInner(pos, -1); node; node = node.parent) {
      if (wanted(node)) return true;
    }
    return false;
  };
  if (ancestor(at, (node) => BLOCKS.has(node.name) && at <= node.to)) return true;
  if (line.from === 0 || line.text.trim() !== "") return false;
  return ancestor(
    line.from - 1,
    (node) => node.name === "HTMLBlock" && node.to === line.from - 1 && !/^\s*<(?:pre|script|style|textarea)\b/i.test(state.sliceDoc(node.from, Math.min(node.to, node.from + 20))),
  );
}
