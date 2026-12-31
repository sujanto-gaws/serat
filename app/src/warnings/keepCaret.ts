// The bar takes its height from the bottom of the editor's scroller, so no text moves; a caret line that was in
// view must stay in view, in the same frame (type-warnings.md "Where it sits"; #370; NFR-USE-01). Run from a
// ResizeObserver, which is after layout and before paint. It only scrolls: nothing is written to the note.

import type { EditorView } from "@codemirror/view";

/** The scroller lost `lost` pixels at its bottom. */
export function keepCaretInView(view: EditorView, lost: number): void {
  const scroller = view.scrollDOM;
  const box = scroller.getBoundingClientRect();
  const caret = view.coordsAtPos(view.state.selection.main.head);
  if (!caret || box.height === 0) return;
  const bottom = box.top + scroller.clientTop + scroller.clientHeight;
  // The caret is as tall as the text; the line it is on is as tall as a line.
  const half = Math.max(0, (view.defaultLineHeight - (caret.bottom - caret.top)) / 2);
  const lineTop = caret.top - half;
  const lineBottom = caret.bottom + half;
  const wasInView = lineBottom <= bottom + lost + 1 && lineTop >= box.top - 1;
  if (wasInView && lineBottom > bottom) scroller.scrollTop += Math.ceil(lineBottom - bottom);
}
