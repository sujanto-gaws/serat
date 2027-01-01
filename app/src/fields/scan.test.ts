// Which parts of a note are inline fields (#366; ADR-0021 Amendment 1 §1 and §2). The cases are the index's too
// (crates/serat-parse/tests/field_cases.rs).
import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { describe, expect, it, vi } from "vitest";

import cases from "../../../bench/compat/corpus/inline-fields.json";
import { definitionsField } from "@/editor/linkDefinitions";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { TypeDeclarations } from "@/fields/registry";
import { scanSteps, fieldsIn, noteType } from "@/fields/scan";

export function read(text: string): Array<[string, string, boolean]> {
  // As the editor holds a note: line ends taken off, a byte order mark not part of the text.
  const made = EditorState.create({ doc: text.replace(/^\uFEFF/, ""), extensions: [seratMarkdown(), definitionsField] });
  ensureSyntaxTree(made, made.doc.length, 5000);
  const state = made.update({}).state; // a transaction takes up what has been parsed since
  return fieldsIn(state, [{ from: 0, to: state.doc.length }])
    .filter((field) => field.valueTo > field.valueFrom)
    .map((field) => [field.key, state.sliceDoc(field.valueFrom, field.valueTo), field.onTask]);
}

describe("inline field positions", () => {
  it.each(cases.cases.map((c) => [c.name, c.text, c.fields] as const))("%s", (_name, text, fields) => {
    expect(read(text)).toEqual(fields);
  });

  it("marks a key whose value is still empty", () => {
    const state = EditorState.create({ doc: "status:: \n[due:: ]", extensions: [seratMarkdown()] });
    expect(fieldsIn(state, [{ from: 0, to: state.doc.length }]).map((f) => f.key)).toEqual(["status", "due"]);
  });

  it.each([
    ["---\ntype: project\n---", "project"],
    ["---\ntype: a\ntitle: x\ntype: b # main\n---", "b"],
    ["---\ntype: \"a # b\" # c\n---", "a # b"],
    ["---\ntype: 'a'\n---", "a"],
    ["---\ntype: [a, b]\n---", null],
    ["---\ntype:\n  - a\n---", null],
    ["---\nmeta:\n  type: a\n---", null],
    ["---\ntype:a\n---", null],
    ["type: a", null],
    ["---\ntype: a", null],
  ])("the note's type in %j", (text, type) => {
    expect(noteType(EditorState.create({ doc: text }).doc)).toBe(type);
  });
});

describe("the work a scan does", () => {
  const stateOf = (doc: string) => {
    const made = EditorState.create({ doc, extensions: [seratMarkdown(), definitionsField] });
    ensureSyntaxTree(made, made.doc.length, 20000);
    return made.update({}).state;
  };

  it("finds a place among a long line's code spans by halving, not by trying each", () => {
    const state = stateOf(Array(3).fill("`a`[b]".repeat(800) + "::").join("\n\n"));
    scanSteps.spans = 0;
    fieldsIn(state, [{ from: 0, to: state.doc.length }]);
    // 2,400 spans and some 4,800 brackets looked up: a dozen steps each, where each span in turn is millions.
    expect(scanSteps.spans).toBeGreaterThan(0);
    expect(scanSteps.spans).toBeLessThan(200_000);
  });

  it("reads no more of a long paragraph above what is shown than a footnote's reach", () => {
    const state = stateOf(Array.from({ length: 20_000 }, (_, i) => `status:: a${i}`).join("\n"));
    const from = state.doc.line(15_000).from;
    const to = state.doc.line(15_060).to;
    scanSteps.lines = 0;
    fieldsIn(state, [{ from, to }]);
    expect(scanSteps.lines).toBeGreaterThan(0);
    expect(scanSteps.lines).toBeLessThanOrEqual(161);
  });

  it("a reference link whose text starts like a field is a link; two bracketed fields are two fields", () => {
    for (const text of ["[std::vector][1]", "[std::vector][]", "[std::vector]", "see [std::vector][1] here"]) {
      expect(read(`${text}\n\n[1]: https://a.example\n[std::vector]: https://a.example`), text).toEqual([]);
    }
    expect(read("[x:: 1][y:: 2]")).toEqual([["x", "1", false], ["y", "2", false]]);
  });

  it("a bracketed field inside a link's brackets leaves the link one", () => {
    expect(read("[a [k:: v] b](u.md)")).toEqual([]);
    expect(read("[k:: v](u.md) and [k:: w]")).toEqual([["k", "w", false]]);
  });
});

describe("the declarations", () => {
  it("are asked again after a redraw that threw", async () => {
    const ask = vi.fn(async () => ({ kind: "ready" as const, value: { types: [], truncated: false } }));
    let broken = true;
    const types = new TypeDeclarations(ask, () => {
      if (broken) throw new Error("no redraw");
    });
    await expect(types.refresh()).rejects.toThrow("no redraw");
    broken = false;
    await types.refresh();
    expect(ask).toHaveBeenCalledTimes(2);
  });
});
