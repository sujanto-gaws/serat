// The app's side of the list it shares with the parser (#424, #426; FR-NAV-01, FR-EDT-03).

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { frontmatterSpan } from "@/panes/locate";

interface Case {
  name: string;
  text: string;
  properties_start: number | null;
  body_start: number | null;
}

const { cases } = JSON.parse(
  readFileSync(resolve(__dirname, "../../../bench/compat/corpus/frontmatter-span.json"), "utf8"),
) as { cases: Case[] };

describe("frontmatterSpan reads the shared list", () => {
  it.each(cases)("$name", ({ text, properties_start, body_start }) => {
    const span = frontmatterSpan(text);
    const bytes = (index: number): number => new TextEncoder().encode(text.slice(0, index)).length;
    expect(span && [bytes(span.properties), bytes(span.body)]).toEqual(
      properties_start === null ? null : [properties_start, body_start],
    );
  });
});
