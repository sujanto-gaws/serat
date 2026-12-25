// Tasks #300 and #329 (NFR-REL): CodeMirror stops a parse after 20 ms of wall time and finishes it later,
// so on a loaded machine a new or edited state or view can hold a partial tree. A test that reads the tree,
// or decorations built from it, finishes the parse first. The deadline only bounds a parser that hangs.

import { ensureSyntaxTree, forceParsing } from "@codemirror/language";
import type { EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { expect } from "vitest";

export const PARSE_DEADLINE_MS = 30_000;
const PARSE_INCOMPLETE = `parse incomplete after ${PARSE_DEADLINE_MS / 1000} s`;

/** Repeats `step` (each call resumes the parse) until it succeeds; the bound is not read from `Date.now`, the clock CodeMirror slices by. */
function untilParsed(step: () => boolean): void {
  const end = performance.now() + PARSE_DEADLINE_MS;
  let done = step();
  while (!done && performance.now() < end) done = step();
  expect(done, PARSE_INCOMPLETE).toBe(true);
}

/**
 * A copy of `state` whose `syntaxTree` covers the document (`ensureSyntaxTree` alone leaves the field stale).
 * The empty transaction is the one fields see when a parse completes; after a finished parse it changes nothing.
 */
export function parsed(state: EditorState): EditorState {
  untilParsed(() => ensureSyntaxTree(state, state.doc.length, PARSE_DEADLINE_MS) !== null);
  return state.update({}).state;
}

/** Finishes the view's parse and dispatches, so that the plugins redecorate. */
export function finishParse(view: EditorView): void {
  untilParsed(() => forceParsing(view, view.state.doc.length, PARSE_DEADLINE_MS));
}
