// A note that starts with a byte order mark (#428; FR-EDT-01, NFR-REL-01; ADR-0008, ADR-0016 §1). The mark is
// part of line 0's text, so every position is as ADR-0016 has it; what this adds is that no edit made here moves it
// or takes it away, and that the caret has one stop at the start of the note, not one on each side of a character
// nobody sees. A note without a mark is not touched: its transactions, and so its patches, are what they were.
//
// Two things do not pass here. What comes from the disk says so (`fromDisk`) and may add or remove the mark. Undo
// and redo are never filtered by CodeMirror; they replay what did pass.

import { Annotation, EditorSelection, EditorState, type Extension, MapMode, Transaction, type TransactionSpec } from "@codemirror/state";
import { EditorView } from "@codemirror/view";

const MARK = "\uFEFF";

/** On a transaction that brings in the file as it is on disk: the mark is then the disk's to add or remove. */
export const fromDisk = Annotation.define<boolean>();

/** Where the caret starts in a note just opened: after the mark, if there is one. */
export const startOfText = (text: string): number => (text.startsWith(MARK) ? MARK.length : 0);

const marked = (doc: { sliceString(from: number, to: number): string }): boolean => doc.sliceString(0, 1) === MARK;

/** The selection with no end before the mark, or null when none is. */
function behindMark(selection: EditorSelection): EditorSelection | null {
  if (selection.ranges.every((r) => r.from > 0)) return null;
  return EditorSelection.create(
    selection.ranges.map((r) => EditorSelection.range(Math.max(r.anchor, 1), Math.max(r.head, 1))),
    selection.mainIndex,
  );
}

/** `tr` with the mark left where it is, or null when `tr` leaves it there by itself. */
function keepMark(tr: Transaction): TransactionSpec | null {
  // Moving or copying a line takes its text as it stands, the first line's mark included.
  const carries = tr.isUserEvent("move.line") || tr.isUserEvent("input.copyline");
  let touches = false;
  const changes: Array<{ from: number; to: number; insert: string }> = [];
  /** Where in the new document a mark stands that will not: the copies carried, and the first one if moved. */
  const taken: number[] = [];
  tr.changes.iterChanges((fromA, toA, fromB, _toB, inserted) => {
    let insert = inserted.toString();
    if (fromA === 0) touches = true;
    if (carries && insert.includes(MARK)) {
      touches = true;
      for (let i = insert.indexOf(MARK); i !== -1; i = insert.indexOf(MARK, i + 1)) taken.push(fromB + i);
      insert = insert.replaceAll(MARK, "");
    }
    const from = Math.max(fromA, 1);
    const to = Math.max(toA, 1);
    if (from < to || insert !== "") changes.push({ from, to, insert });
  });
  if (!touches) return null;
  const moved = tr.changes.mapPos(0, 1, MapMode.TrackAfter); // null when the change deletes it
  if (moved !== null) taken.push(moved);
  const to = (p: number): number => 1 + p - taken.filter((at) => at < p).length;
  return {
    changes,
    selection: EditorSelection.create(
      tr.newSelection.ranges.map((r) => EditorSelection.range(to(r.anchor), to(r.head))),
      tr.newSelection.mainIndex,
    ),
    effects: tr.effects,
    scrollIntoView: tr.scrollIntoView,
    userEvent: tr.annotation(Transaction.userEvent),
  };
}

export const byteOrderMark: Extension = [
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
