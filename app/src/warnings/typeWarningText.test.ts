// The words of type-warnings.md, "Wording" and "A value that can't be read" (#370, #379; FR-STR-01, FR-STR-05).
import { describe, expect, it } from "vitest";

import type { NoteWarnings } from "@/ipc/generated/NoteWarnings";
import type { RefusalReason } from "@/ipc/generated/RefusalReason";
import type { TypeRegistry } from "@/ipc/generated/TypeRegistry";
import type { TypeWarning } from "@/ipc/generated/TypeWarning";
import { barContent, moreThan, notListed, spoken, warningRows } from "./typeWarningText";

const types = (values: string[]): TypeRegistry => ({
  truncated: false,
  types: [{ name: "project", fields: [{ name: "status", kind: "text", list: false, required: false, values, default: null }] }],
});
const said = (w: TypeWarning[], registry: TypeRegistry | null = null) =>
  warningRows(w, "project", registry).map((r) => [r.sentence.map((s) => s.text).join(""), r.short]);
const date = (value: string, field = "due"): TypeWarning => ({ kind: "not_coercible", field, value, expected: "date" });
const answer = (warnings: TypeWarning[], extra: Partial<NoteWarnings> = {}): NoteWarnings => ({
  indexed_hash: "h",
  type_name: "project",
  check: { kind: "checked" },
  warnings,
  total: warnings.length,
  ...extra,
});

describe("one sentence and one short form for each thing the index says", () => {
  it("words a value of the wrong kind", () => {
    expect(said([date("soon")])).toEqual([["due is not a date: \u201Csoon\u201D. It is kept as text.", "due is not a date"]]);
    expect(said([{ kind: "not_coercible", field: "n", value: "x", expected: "number" }])[0]![1]).toBe("n is not a number");
    expect(said([{ kind: "not_coercible", field: "d", value: "x", expected: "boolean" }])[0]![1]).toBe("d is not true or false");
  });

  it("puts several bad values of one field in one row that counts them all", () => {
    const five = ["soon", "later", "tbd", "a", "b"].map((v) => date(v));
    const rows = warningRows(five, "project", null);
    expect(rows).toHaveLength(1);
    expect(rows[0]!.count).toBe(5);
    expect(rows[0]!.sentence[0]!.text).toBe("due has 5 values that are not dates: \u201Csoon\u201D, \u201Clater\u201D, \u201Ctbd\u201D and 2 more.");
  });

  it("words missing, several values and the type's case", () => {
    expect(
      said([
        { kind: "missing", field: "owner" },
        { kind: "several_values", field: "status", count: 3 },
        { kind: "type_case", written: "Project", declared: "project" },
      ]),
    ).toEqual([
      ["owner is required and missing.", "owner is missing"],
      ["status has 3 values, and project allows one.", "status has 3 values"],
      ["No type \u201CProject\u201D. Did you mean \u201Cproject\u201D?", "No type \u201CProject\u201D. Did you mean \u201Cproject\u201D?"],
    ]);
  });

  it("lists up to six allowed values, then the first five", () => {
    const wrong: TypeWarning = { kind: "not_in_values", field: "status", value: "activ" };
    expect(said([wrong], types(["active", "waiting", "done"]))).toEqual([
      ["status is \u201Cactiv\u201D. It can be active, waiting or done.", "status is not a listed value"],
    ]);
    const twelve = Array.from({ length: 12 }, (_, i) => `v${i}`);
    expect(said([wrong], types(twelve))[0]![0]).toBe("status is \u201Cactiv\u201D. It can be v0, v1, v2, v3, v4 or one of 7 others.");
    expect(said([wrong], null)[0]![0]).toBe("status is \u201Cactiv\u201D, which is not a listed value.");
    // No list and several values: nothing after the sentence.
    const two: TypeWarning[] = [{ kind: "not_in_values", field: "status", value: "a" }, { kind: "not_in_values", field: "status", value: "b" }];
    expect(said(two, null)[0]![0]).toBe("status has 2 values that are not listed: \u201Ca\u201D and \u201Cb\u201D.");
    expect(said(two, types(["c"]))[0]![0]).toBe("status has 2 values that are not listed: \u201Ca\u201D and \u201Cb\u201D. It can be c.");
  });

  it("cuts a value at 40 characters and shows what is hidden in it", () => {
    expect(said([date("\u{1F600}".repeat(41))])[0]![0]).toContain(`\u201C${"\u{1F600}".repeat(40)}\u2026\u201D`);
    expect(said([date("a\u202Eb")])[0]![0]).not.toContain("\u202E");
  });

  it.each<[RefusalReason, string, string]>([
    ["syntax", "the line is written in a way Serat doesn't read", "Write due: value on one line, with a space after the colon and no quotes around due."],
    ["unquoted_link", "a link in a list has no quotes", 'Put each link in quotes: - "[[Ann]]"'],
    ["continued", "it goes on past its line, or a bracket is left open", "Put the whole value on the due: line. For a list, leave nothing after the colon and put each item on its own line below. A bracket that is only text, as in [0, 5), needs quotes around the value."],
    ["block_text", "it is a block of text, marked | or >", "Put the text on the due: line."],
    ["quote", "a quote never closes", "Close the quote on the same line."],
    ["nested", "it has a list or named values inside it, or uneven indentation", "Write one value, or a list of plain items, all indented alike. An item that is only text, such as a: b or [a], goes in quotes."],
  ])("words a value that can't be read: %s", (reason, why, write) => {
    expect(said([{ kind: "unreadable", field: "due", reason }])).toEqual([
      [`due in the properties can't be read: ${why}. Queries leave it out and the note is unchanged. ${write}`, "due can't be read"],
    ]);
  });

  it("says of an unreadable `type` that the note is not checked, and gives the bar no type", () => {
    const content = barContent("a/Alpha.md", answer([{ kind: "unreadable", field: "type", reason: "quote" }], { type_name: null, check: { kind: "undeclared" } }), null)!;
    expect(content.heading).toBe("Alpha");
    expect(content.rows[0]!.sentence.map((s) => s.text).join("")).toBe(
      "type in the properties can't be read: a quote never closes. Until it can, the note has no type and is not checked. The note is unchanged. Close the quote on the same line.",
    );
    expect(content.rows[0]!.unreadable).toBeUndefined();
  });
});

describe("the bar's content and its counts", () => {
  it("counts warnings, never rows", () => {
    const content = barContent("Alpha.md", answer([date("a"), date("b"), date("c"), { kind: "missing", field: "owner" }, { kind: "missing", field: "x" }], { total: 40 }), null)!;
    expect(content.rows).toHaveLength(3);
    expect(moreThan(content, 2)).toBe(36);
    expect(content.total - content.received).toBe(35);
  });

  it("names the note and its type", () => {
    expect(barContent("Projects/Alpha.md", answer([date("a")]), null)!.heading).toBe("Alpha, a project note");
    expect(barContent("Alpha.md", answer([date("a")], { type_name: "event" }), null)!.heading).toBe("Alpha, an event note");
  });

  it("speaks at most three short forms, then how many more", () => {
    const five: TypeWarning[] = ["a", "b", "c", "d", "e"].map((field) => ({ kind: "missing", field }));
    expect(spoken(barContent("Alpha.md", answer(five), null)!)).toBe("Alpha: a is missing. b is missing. c is missing. and 2 more.");
    expect(spoken(barContent("Alpha.md", answer(five.slice(0, 2)), null)!)).toBe("Alpha: a is missing. b is missing.");
  });

  it("says so when names are too long for any warning to be listed", () => {
    const content = barContent("Alpha.md", answer([], { total: 3 }), null)!;
    expect(content.rows).toEqual([]);
    expect(spoken(content)).toBe("Alpha: 3 warnings, not listed because a name is very long.");
    expect(notListed(1)).toBe("1 warning, not listed because a name is very long.");
  });

  it("takes a type note's problems as they are, under the file's name", () => {
    const content = barContent("types/project.md", answer([], { check: { kind: "type_note", problems: ["entry 2 refused"] } }), null)!;
    expect(content.heading).toBe("project.md, a type note");
    expect(content.rows.map((r) => r.short)).toEqual(["entry 2 refused"]);
    expect(barContent("p.md", answer([], { check: { kind: "type_note", problems: [] } }), null)).toBeNull();
  });
});
