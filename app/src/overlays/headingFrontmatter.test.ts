// Where a heading or block link lands in a note with `---` lines at its top (#424; FR-NAV-01, FR-EDT-03,
// US-04). The properties block is what the parser takes (comrak's front matter): an optional byte order mark,
// an opening `---`, and a later line, never the second, that is exactly `---`. Anything else is body.

import { describe, expect, it } from "vitest";

import { blockOffsetsById, headingDocOffset, headingOffsetByName } from "@/overlays/headingTarget";
import { frontmatterSpan } from "@/panes/locate";

/** Document offset of the last line of `raw` that starts with `text` (CRLF counts one). */
const at = (raw: string, text: string): number => {
  const doc = raw.replace(/\r\n/g, "\n");
  return doc.lastIndexOf(`\n${text}`) + 1;
};
const bytes = (raw: string, index: number): number => new TextEncoder().encode(raw.slice(0, index)).length;

describe("a heading between a leading rule and a line the parser does not close on", () => {
  it.each([
    ["dots", "---\nintro\n\n## Plan\n\ntext\n...\nmore\n"],
    ["`---` with a blank after it", "---\nintro\n\n## Plan\n\ntext\n--- \nmore\n"],
  ])("is found by a link and by the switcher (%s)", (_closer, raw) => {
    expect(headingOffsetByName(raw, "Plan")).toBe(at(raw, "## Plan"));
    expect(headingDocOffset(raw, bytes(raw, raw.indexOf("## Plan")), "Plan")).toBe(at(raw, "## Plan"));
  });

  it("is found when the second line is `---` too, which closes nothing", () => {
    const raw = "---\n---\n\n## Plan\n";
    expect(headingOffsetByName(raw, "Plan")).toBe(at(raw, "## Plan"));
  });
});

describe("a note that starts with a byte order mark", () => {
  const props = "\uFEFF---\n# Plan\nowner: see ^a1\n\nstatus: open\n---\n\n## Plan\n\nbody ^a1\n";

  it.each([
    ["LF", props],
    ["CRLF", props.replace(/\n/g, "\r\n")],
  ])("does not take a comment in its properties for a heading (%s)", (_ends, raw) => {
    expect(headingOffsetByName(raw, "Plan")).toBe(at(raw, "## Plan"));
    expect(headingDocOffset(raw, 9999, "Plan")).toBe(at(raw, "## Plan"));
  });

  it("does not take the last property line, above the closing `---`, for a heading", () => {
    expect(headingOffsetByName("\uFEFF---\nowner: x\n---\n", "owner: x")).toBeNull();
  });

  it("does not take a block id from its properties", () => {
    expect(blockOffsetsById(props, "^a1")?.caret).toBe(at(props, "body ^a1"));
  });

  it("finds a block id in a note that starts with a list and has no properties", () => {
    const raw = "\uFEFF- x\ntext ^a1\n---";
    expect(blockOffsetsById(raw.slice(1), "^a1")).not.toBeNull();
    expect(blockOffsetsById(raw, "^a1")?.caret).toBe(at(raw, "text ^a1"));
  });

  it.each([
    ["an indented id on the first line", "   ^a1"],
    ["an id on the first line", "text ^a1"],
    ["an id in a fence indented on the first line", "   ```\n^a1"],
    ["an id below the first line", "# h\n\ntext ^a1"],
    ["a list named from the line after it", "- x\n\n^a1"],
  ])("finds the same block with the mark as without: %s", (_what, text) => {
    const without = blockOffsetsById(text, "^a1");
    const past = (at: number): number => (at > 0 ? at + 1 : 0); // offset 0 is before the mark
    expect(blockOffsetsById(`\uFEFF${text}`, "^a1")).toEqual(
      without && { caret: past(without.caret), top: past(without.top) },
    );
  });

  it("finds a heading on its first line", () => {
    const raw = "\uFEFF# Plan\n\ntext\n";
    expect(headingOffsetByName(raw, "Plan")).toBe(0);
  });
});

describe("frontmatterSpan", () => {
  it.each([
    ["---\na: 1\n---\nbody", 4, 13],
    ["---\r\na: 1\r\n---\r\nbody", 5, 16],
    ["\uFEFF---\na: 1\n---", 5, 13],
    ["---\n\n---\n", 4, 9],
    ["---\n---\na: 1\n---\n", 4, 17],
    ["---\n---\na: 1\n---", 4, 16],
    ["---\na: 1\n----\n---\n", 4, 18],
  ])("%j", (text, properties, body) => {
    expect(frontmatterSpan(text)).toEqual({ properties, body });
  });

  it.each(["", "body", "---\n---\n", "---\na: 1\n", "---\na: 1\n...\n", "---\na: 1\n--- \n", "--- \na: 1\n---\n", "---\na: 1\n----\n", "---\na: 1\n----\n---", "---\na: 1\n--- \n---"])(
    "%j has none",
    (text) => expect(frontmatterSpan(text)).toBeNull(),
  );
});
