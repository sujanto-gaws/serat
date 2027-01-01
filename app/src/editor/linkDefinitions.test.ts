// Which lines of a note define a reference link's label (#448; FR-EDT-02 v1.35; NFR-PRF-02, NFR-REL-01).
import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";

import { definedIn, definitionsField } from "@/editor/linkDefinitions";

const defined = (doc: string): string => EditorState.create({ doc, extensions: [definitionsField] }).field(definitionsField).key;

describe("definition lines", () => {
  it.each([
    "[a]: https://a.example/",
    "   [a]: Note.md",
    "> [a]: Note.md",
    ">>   > [a]: Note.md",
    "[a]:<a b> 't'",
    '[a]: Note.md "t"  ',
    "[a]: Note.md (t)",
    '[a]: Note.md "a title that goes on',
  ])("defines: %s", (line) => expect(defined(line)).toBe("a"));

  it.each([
    "> [Alice]: hi there, how",
    "[Bob]: fine, you?",
    "[a]: well (maybe), yes",
    '[a]: x "y" z',
    "[a]:",
    "    [a]: Note.md",
    "[^1]: a footnote",
    "[ ]: Note.md",
    "see [a]: Note.md",
  ])("defines nothing: %s", (line) => expect(defined(line)).toBe(""));

  // Each of these would not end if one part of the pattern could be matched in two ways.
  it("reads a deeply quoted line, and long runs after the colon, at once", () => {
    const deep = "> ".repeat(5000);
    expect(defined(`${deep}x]: y`)).toBe("");
    expect(defined(`${deep}see x[1]: y`)).toBe("");
    expect(defined(`${">".repeat(5000)}     [a]: y`)).toBe("");
    expect(defined(`${deep}[a]: y`)).toBe("a");
    const blanks = " ".repeat(20_000);
    expect(defined(`[a]:${blanks}y${blanks}"${blanks}"${blanks}z`)).toBe("");
    expect(defined(`[a]: ${'"'.repeat(20_000)} z`)).toBe("");
  });

  it("a widget depends on the defined labels in its own text", () => {
    const counts = new Map([["a b", 1], ["c", 2]]);
    expect([...definedIn(["x [A  B][] [d]", "no brackets", "[[C]]"], counts)]).toEqual(["a b", "c"]);
  });
});

describe("the labels a widget names", () => {
  const counts = new Map([["a", 1]]);

  it("are read past escaped marks", () => {
    expect([...definedIn(["\\[x] [a] \\[a\\] \\\\[a]"], counts)]).toEqual(["a"]);
    expect([...definedIn(["\\[a]"], counts)]).toEqual([]);
  });

  it("a long run of escaped brackets is read at once", () => {
    const before = performance.now();
    expect(definedIn(["\\[".repeat(100_000)], counts).size).toBe(0);
    expect(performance.now() - before).toBeLessThan(1000);
  });
});
