// A note that starts with a byte order mark (#428; FR-EDT-01, NFR-REL-01; ADR-0008, ADR-0016 §1). The mark is
// part of line 0's text, so every position is as ADR-0016 has it; what this adds is that no edit made here moves it
// or takes it away, and that the caret has one stop at the start of the note, not one on each side of a character
// nobody sees. A note without a mark is not touched: its transactions, and so its patches, are what they were.
//
// Two things do not pass here. What comes from the disk says so (`fromDisk`) and may add or remove the mark. Undo
// and redo are never filtered by CodeMirror; they replay what did pass.

import { getIndentUnit, indentService, indentString } from "@codemirror/language";
import {
  Annotation,
  ChangeSet,
  countColumn,
  EditorSelection,
  EditorState,
  type Extension,
  MapMode,
  StateEffect,
  type Text,
  type Transaction,
  type TransactionSpec,
} from "@codemirror/state";
import { EditorView } from "@codemirror/view";

const MARK = "\uFEFF";

/** On a transaction that brings in the file as it is on disk: the mark is then the disk's to add or remove. */
export const fromDisk = Annotation.define<boolean>();

/** Where the caret starts in a note just opened: after the mark, if there is one. */
export const startOfText = (text: string): number => (text.startsWith(MARK) ? MARK.length : 0);

const marked = (doc: Text): boolean => doc.sliceString(0, 1) === MARK;

/** The selection with no end before the mark, or null when none is. */
function behindMark(selection: EditorSelection): EditorSelection | null {
  if (selection.ranges.every((r) => r.from > 0)) return null;
  return EditorSelection.create(
    selection.ranges.map((r) => EditorSelection.range(Math.max(r.anchor, 1), Math.max(r.head, 1))),
    selection.mainIndex,
  );
}

const behindMarkOr = (selection: EditorSelection): EditorSelection => behindMark(selection) ?? selection;

/** Where `insert` holds a mark that must not come with it, or -1. That is the note's own mark, carried along by the
 * edit, and one that pasted or dropped text would put beside it. Any other mark is text, and stays. */
function surplus(tr: Transaction, from: number, to: number, insert: string): number {
  const start = tr.startState.doc;
  // A line moved up over the first one puts that line, mark and all, after a line break.
  if (tr.isUserEvent("move.line")) return tr.changes.touchesRange(0) && insert === `\n${start.line(1).text}` ? 1 : -1;
  // A copy of the first lines: above them as it stands, below them after a line break.
  if (tr.isUserEvent("input.copyline")) {
    if (from === 0) return insert.startsWith(MARK) ? 0 : -1;
    return insert === `\n${start.sliceString(0, from)}` ? 1 : -1;
  }
  if (from <= 1 && insert.startsWith(MARK)) return 0;
  return from === 0 && to > 0 ? insert.indexOf(MARK) : -1; // the change takes the mark and gives it back elsewhere
}

/** The indentation of the first line behind its mark: the columns it has, and the text that makes them. */
function firstIndent(state: EditorState): { text: string; columns: number } {
  const text = /^[ \t]*/.exec(state.doc.line(1).text.slice(MARK.length))![0];
  return { text, columns: countColumn(text, state.tabSize) };
}

/** Every annotation `tr` was made with. CodeMirror has no public way to list them, and a rewritten transaction
 * that lost one would no longer be the same edit (bomCaret.test.ts holds this to the version in use). */
const annotationsOf = (tr: Transaction): Annotation<unknown>[] => [
  ...(tr as unknown as { annotations: readonly Annotation<unknown>[] }).annotations,
];

/** `tr` with the mark left where it is, or null when `tr` leaves it there by itself. */
function keepMark(tr: Transaction): TransactionSpec | null {
  const start = tr.startState;
  // A transpose right behind the mark would swap it with the first character. Nothing is transposed there, as at
  // the start of a note without a mark.
  let atStart = false;
  tr.changes.iterChangedRanges((from) => void (atStart ||= from === 0));
  if (atStart && tr.isUserEvent("move.character")) return { selection: start.selection };
  // CodeMirror counts the mark as a column of indentation, so what it takes off the first line is worked out here.
  const indented = firstIndent(start);
  const outdent = tr.isUserEvent("delete.dedent");
  let outdented = false;
  let touches = false;
  const changes: Array<{ from: number; to: number; insert: string }> = [];
  /** Where in the new document a mark stands that will not. */
  const taken: number[] = [];
  tr.changes.iterChanges((fromA, toA, fromB, _toB, inserted) => {
    if (outdent && fromA <= MARK.length + indented.text.length) {
      outdented = true;
      return;
    }
    let insert = inserted.toString();
    if (fromA === 0) touches = true;
    const mark = surplus(tr, fromA, toA, insert);
    if (mark !== -1) {
      touches = true;
      taken.push(fromB + mark);
      insert = insert.slice(0, mark) + insert.slice(mark + 1);
    }
    const from = Math.max(fromA, 1);
    const to = Math.max(toA, 1);
    if (from < to || insert !== "") changes.push({ from, to, insert });
  });
  if (outdented) {
    const want = indentString(start, Math.max(0, indented.columns - getIndentUnit(start)));
    let same = 0;
    while (same < want.length && want[same] === indented.text[same]) same += 1;
    const from = MARK.length + same;
    const to = MARK.length + indented.text.length;
    if (from < to || same < want.length) changes.push({ from, to, insert: want.slice(same) });
    const set = start.changes(changes);
    return {
      changes: set,
      selection: behindMarkOr(start.selection.map(set, 1)),
      effects: tr.effects,
      scrollIntoView: tr.scrollIntoView,
      annotations: annotationsOf(tr),
    };
  }
  if (!touches) return null;
  const moved = tr.changes.mapPos(0, 1, MapMode.TrackAfter); // null when the change deletes it
  if (moved !== null) taken.push(moved);
  // From what `tr` would have made to what is made instead: positions in its effects and selection follow.
  const fix = ChangeSet.of([...taken.map((at) => ({ from: at, to: at + 1 })), { from: 0, insert: MARK }], tr.newDoc.length);
  return {
    changes,
    selection: behindMarkOr(tr.newSelection.map(fix, 1)),
    effects: StateEffect.mapEffects(tr.effects, fix),
    scrollIntoView: tr.scrollIntoView,
    annotations: annotationsOf(tr),
  };
}

/** What comes from the disk, as the changes to make one after the other. A mark it adds goes in first and alone:
 * undo and redo are mapped through it, and one change holding the mark and the text behind it would let them
 * put text before the mark. */
export function newMarkFirst(doc: Text, changes: ChangeSet): ChangeSet[] {
  const rest: Array<{ from: number; to: number; insert: string }> = [];
  let adds = false;
  changes.iterChanges((fromA, toA, _fromB, _toB, inserted) => {
    let insert = inserted.toString();
    if (fromA === 0 && insert.startsWith(MARK) && !marked(doc)) {
      adds = true;
      insert = insert.slice(MARK.length);
    }
    rest.push({ from: fromA + MARK.length, to: toA + MARK.length, insert });
  });
  if (!adds) return [changes];
  return [ChangeSet.of({ from: 0, insert: MARK }, doc.length), ChangeSet.of(rest, doc.length + MARK.length)];
}

/** Enter on the first line indents by what stands behind the mark, not by the mark. */
const firstLineIndent = indentService.of((context, pos) =>
  marked(context.state.doc) && context.state.doc.lineAt(pos).number === 1 ? firstIndent(context.state).columns : undefined,
);

export const byteOrderMark: Extension = [
  firstLineIndent,
  EditorState.transactionFilter.of((tr) => {
    if (tr.docChanged && !tr.annotation(fromDisk) && marked(tr.startState.doc)) {
      const kept = keepMark(tr);
      if (kept) return kept;
    }
    const selection = marked(tr.newDoc) ? behindMark(tr.newSelection) : null;
    return selection ? [tr, { selection, sequential: true }] : tr;
  }),
  // A line copied whole would carry the mark to wherever it is pasted.
  EditorView.clipboardOutputFilter.of((text, state) => (marked(state.doc) && text.startsWith(MARK) ? text.slice(1) : text)),
];
