// Which `[text]` of a note is a reference link (#448; FR-EDT-02 v1.35; NFR-PRF-02): the labels the note
// defines, `[label]: destination`. Brackets are hidden only around a link, so `[x]` and `[sic]` keep theirs.
// The whole note is read once, when its state is made; after that only the lines a change touches. The match is
// by line, not by block: a line that looks like a definition counts wherever it stands (in a code fence too),
// and one whose destination is on the next line does not count, so its brackets stay.

import { StateField, type Text } from "@codemirror/state";
import type { SyntaxNode } from "@lezer/common";

/**
 * A definition's line: quote marks, `[label]:`, a destination, and after it nothing or a title. `^` first in the
 * label is a footnote's definition. No part can be matched in two ways (a line is read on the input path): each
 * space after a `>` belongs to that `>`, and the text after the destination starts with a blank.
 */
const DEFINITION =
  /^ {0,3}(?:> {0,4})*\[(?!\^)((?:\\.|[^\\[\]])+)\]:[ \t]*(?:<[^<>]*>|[^\s<]\S*)(?:[ \t]+(?:"[^"]*(?:"[ \t]*)?|'[^']*(?:'[ \t]*)?|\([^()]*(?:\)[ \t]*)?)|[ \t]*)$/;

export const normalLabel = (label: string): string => label.trim().replace(/\s+/g, " ").toLowerCase();

interface Definitions {
  counts: ReadonlyMap<string, number>;
  /** The defined labels, one per line: equal as long as the same labels are defined. */
  key: string;
}

function count(counts: Map<string, number>, line: string, by: 1 | -1): boolean {
  if (line.indexOf("]:") < 0) return false;
  const found = DEFINITION.exec(line);
  if (!found) return false;
  const label = normalLabel(found[1]!);
  if (label === "") return false;
  const now = (counts.get(label) ?? 0) + by;
  if (now > 0) counts.set(label, now);
  else counts.delete(label);
  return true;
}

const made = (counts: Map<string, number>): Definitions => ({ counts, key: [...counts.keys()].sort().join("\n") });

function linesTouched(doc: Text, ranges: Array<[number, number]>): Set<number> {
  const numbers = new Set<number>();
  for (const [from, to] of ranges) {
    for (let n = doc.lineAt(from).number, end = doc.lineAt(to).number; n <= end; n++) numbers.add(n);
  }
  return numbers;
}

export const definitionsField = StateField.define<Definitions>({
  create(state) {
    const counts = new Map<string, number>();
    for (const line of state.doc.iterLines()) count(counts, line, 1);
    return made(counts);
  },
  update(value, tr) {
    if (!tr.docChanged) return value;
    const before: Array<[number, number]> = [];
    const after: Array<[number, number]> = [];
    tr.changes.iterChangedRanges((fromA, toA, fromB, toB) => {
      before.push([fromA, toA]);
      after.push([fromB, toB]);
    });
    const counts = new Map(value.counts);
    let touched = false;
    for (const n of linesTouched(tr.startState.doc, before)) touched = count(counts, tr.startState.doc.line(n).text, -1) || touched;
    for (const n of linesTouched(tr.state.doc, after)) touched = count(counts, tr.state.doc.line(n).text, 1) || touched;
    return touched ? made(counts) : value;
  },
});

/** Anything in square brackets that could name a definition. An escaped mark is taken first and alone, so that a
 * run of `\[` is not read again from each of them. */
const LABEL = /\\[^]|\[((?:\\.|[^\\[\]])+)\]/g;

/** The defined labels that `texts` name: all that a widget drawing them depends on. */
export function definedIn(texts: readonly string[], counts: ReadonlyMap<string, number>): ReadonlySet<string> {
  const used = new Set<string>();
  if (counts.size === 0) return used;
  for (const text of texts) {
    if (text.indexOf("[") < 0) continue;
    for (const found of text.matchAll(LABEL)) {
      if (found[1] === undefined) continue;
      const label = normalLabel(found[1]);
      if (counts.has(label)) used.add(label);
    }
  }
  return used;
}

/**
 * Whether the brackets of a `Link` or `Image` are a link's: a destination in round brackets after them, or a
 * reference (`[a][b]`, `[a][]`, `[a]`) whose label is in `defined`.
 */
export function isLink(node: SyntaxNode, slice: (from: number, to: number) => string, defined: (label: string) => boolean): boolean {
  const [open, close, next] = node.getChildren("LinkMark");
  if (!open || !close) return false;
  if (next && slice(next.from, next.to) === "(") return true;
  const label = node.getChild("LinkLabel");
  const named = label ? slice(label.from + 1, label.to - 1) : "";
  return defined(normalLabel(named || slice(open.to, close.from)));
}
