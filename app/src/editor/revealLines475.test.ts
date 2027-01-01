// A construct broken over lines (#475; FR-EDT-02, US-02; ADR-0006): each of its marks shows or hides by the
// line it is on, and nothing hidden crosses a line break, which CodeMirror refuses from a view plugin.
// Through a mounted view, so that the text is what is on screen.

import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it } from "vitest";

import { definitionsField } from "@/editor/linkDefinitions";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { revealMarkersPlugin } from "@/editor/reveal";

let view: EditorView | undefined;
const thrown: unknown[] = [];
afterEach(() => {
  view?.destroy();
  view = undefined;
  document.body.innerHTML = "";
  expect(thrown.splice(0)).toEqual([]);
});

/** `note`, then an empty line and `end`, where the caret starts: none of the note's lines is selected. */
function open(note: string): EditorView {
  const doc = `${note}\n\nend`;
  const state = EditorState.create({
    doc,
    selection: { anchor: doc.length },
    extensions: [
      seratMarkdown(),
      definitionsField,
      revealMarkersPlugin,
      // A plugin that throws is logged and dropped, not thrown to the caller.
      EditorView.exceptionSink.of((e) => thrown.push(e)),
    ],
  });
  ensureSyntaxTree(state, doc.length, 5000);
  return (view = new EditorView({ state, parent: document.body }));
}

/** The text on screen of the note's lines, with the selection from line `from` to line `to` (0: at `end`). */
function shown(v: EditorView, note: string, from: number, to = from): string[] {
  const { doc } = v.state;
  const anchor = from === 0 ? doc.length : doc.line(from).from;
  v.dispatch({ selection: { anchor, head: to === from ? anchor : doc.line(to).to } });
  return [...v.contentDOM.querySelectorAll(".cm-line")].slice(0, note.split("\n").length).map((l) => l.textContent ?? "");
}

// The note, then what each of its lines reads with no caret on it. With one, it reads as written.
const BROKEN: Array<[string, string, string[]]> = [
  ["a wikilink", "[[Alpha\nBeta]]", ["Alpha", "Beta"]],
  ["a wikilink over three lines", "[[a\nb\nc]]", ["a", "b", "c"]],
  ["a wikilink with text around it", "see [[Alpha\nBeta]] too", ["see Alpha", "Beta too"]],
  ["an embed", "![[Alpha\nBeta]]", ["Alpha", "Beta"]],
  ["a highlight", "==one\ntwo==", ["one", "two"]],
  ["a wikilink in a quote", "> [[a\n> b]]", ["a", "b"]],
  ["emphasis", "*one\ntwo*", ["one", "two"]],
  ["strong emphasis", "**one\ntwo**", ["one", "two"]],
  ["strikethrough", "~~one\ntwo~~", ["one", "two"]],
  ["a code span", "`one\ntwo`", ["one", "two"]],
  ["a Markdown link's label", "[one\ntwo](u.md)", ["one", "two"]],
  ["an image's label", "![one\ntwo](u.png)", ["one", "two"]],
  ["a link's destination on the next line", "[a](\nu.md)", ["a", ""]],
  ["a link's title on the next line", '[a](u.md\n"t") z', ["a", " z"]],
  ["a link's title broken", '[a](u.md "ti\ntle") z', ["a", " z"]],
  ["a reference's label broken", "[a][la\nbel] z\n\n[la bel]: u", ["a", " z"]],
];

describe.each(BROKEN)("%s broken over lines", (_, note, hidden) => {
  const written = note.split("\n");
  const n = hidden.length;

  it("hides its marks while the caret is elsewhere", () => {
    expect(shown(open(note), note, 0).slice(0, n)).toEqual(hidden);
  });

  it.each(hidden.map((_, i) => i + 1))("shows line %i as written, and only it, with the caret there", (line) => {
    const want = hidden.map((text, i) => (i + 1 === line ? written[i] : text));
    expect(shown(open(note), note, line).slice(0, n)).toEqual(want);
  });

  it("shows every line a selection crosses, and hides them again after", () => {
    const v = open(note);
    expect(shown(v, note, 1, n).slice(0, n)).toEqual(written.slice(0, n));
    expect(shown(v, note, 0).slice(0, n)).toEqual(hidden);
  });
});

describe("a `[[` that is not closed", () => {
  it.each(["[[open\nnext", "[[open\n\nnext]]", "see [[open"])("stays as written: %j", (note) => {
    const v = open(note);
    const written = note.split("\n");
    for (let line = 0; line <= written.length; line++) expect(shown(v, note, line)).toEqual(written);
  });
});

it("the marks shown on a selected line keep the marker class", () => {
  const v = open("[[Alpha\nBeta]]");
  shown(v, "[[Alpha\nBeta]]", 2);
  expect([...v.contentDOM.querySelectorAll(".serat-marker")].map((e) => e.textContent)).toEqual(["]]"]);
});
