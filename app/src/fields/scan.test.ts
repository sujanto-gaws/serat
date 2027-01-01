// Which parts of a note are inline fields (#366; ADR-0021 Amendment 1 §1 and §2). The cases are the index's too
// (crates/serat-parse/tests/field_cases.rs).
import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";

import cases from "../../../bench/compat/corpus/inline-fields.json";
import { definitionsField } from "@/editor/linkDefinitions";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { fieldsIn, noteType } from "@/fields/scan";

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
