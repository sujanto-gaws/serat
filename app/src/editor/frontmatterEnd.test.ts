// Where the editor ends the properties block (#425, #426; FR-EDT-02, NFR-CMP-02, NFR-PRF-02): the list it shares
// with the parser and with `frontmatterSpan`, and the field that reads it again only when an edit can move it.

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "vitest";

import { textFromString } from "@/editor/patches";
import { frontmatterEndLine, frontmatterField } from "@/editor/reveal";

interface Case {
  name: string;
  text: string;
  properties_start: number | null;
  body_start: number | null;
}

const { cases } = JSON.parse(
  readFileSync(resolve(__dirname, "../../../bench/compat/corpus/frontmatter-span.json"), "utf8"),
) as { cases: Case[] };

/** A lone CR is a line end in the editor (ADR-0016 §1) and none to the index, so here the two differ. */
const LONE_CR: Record<string, number> = {
  "lone CR throughout": 3,
  "lone CR before the closing ---": 3,
  "lone CR after the closing --- at the end of the file": 3,
  "lone CR after the closing ---": 3,
  "lone CR after the opening ---": 3,
};

describe("frontmatterEndLine reads the shared list", () => {
  it.each(cases)("$name", ({ name, text, body_start }) => {
    // The closing line is the one the body's first byte follows.
    const before = body_start === null ? null : new TextDecoder("utf-8", { ignoreBOM: true }).decode(new TextEncoder().encode(text).slice(0, body_start));
    const ruled = before === null ? 0 : before.replace(/\r?\n$/, "").split("\n").length;
    expect(frontmatterEndLine(textFromString(text))).toBe(LONE_CR[name] ?? ruled);
  });

  it("names only cases that are on the list", () => {
    expect(cases.map((c) => c.name)).toEqual(expect.arrayContaining(Object.keys(LONE_CR)));
  });
});

describe("the field holds what reading the whole document gives", () => {
  const PIECES = ["---", "-", "\n", "\n", "\n", "a", "\uFEFF", " ", "\n---\n", "---\n"];
  const STARTS = ["", "---\n", "---\na: 1\n---\nbody\n", "---\n----\na\n---", "\uFEFF---\n\n---\n\n---\n"];

  it("after random edits", () => {
    let seed = 425;
    const random = (n: number): number => (seed = (seed * 48271) % 2147483647) % n;
    let closed = 0;
    for (let run = 0; run < 600; run++) {
      let state = EditorState.create({ doc: STARTS[run % STARTS.length]!, extensions: [frontmatterField] });
      for (let step = 0; step < 40; step++) {
        const changes = Array.from({ length: 1 + (random(8) === 0 ? 1 : 0) }, () => {
          const from = random(state.doc.length + 1);
          const to = random(3) === 0 ? Math.min(state.doc.length, from + 1 + random(6)) : from;
          return { from, to, insert: random(4) === 0 ? "" : PIECES[random(PIECES.length)]! };
        }).sort((a, b) => a.from - b.from);
        if (changes.length === 2 && changes[1]!.from < changes[0]!.to) changes.pop();
        const was = state.doc.toString();
        state = state.update({ changes }).state;
        const held = state.field(frontmatterField);
        expect(held, `run ${run}: ${JSON.stringify(was)} ${JSON.stringify(changes)}`).toBe(frontmatterEndLine(state.doc));
        if (held > 0) closed++;
      }
    }
    expect(closed).toBeGreaterThan(1000); // the edits do reach both kinds of note
  });
});
