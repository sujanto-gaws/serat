// The editor parser's depth guard (#398; NFR-REL-01, FR-EDT-01, NFR-PRF-02): a section too deep to parse is
// plain text, and everything else is parsed exactly as without the guard.

import { commonmarkLanguage } from "@codemirror/lang-markdown";
import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { GFM, type MarkdownParser } from "@lezer/markdown";
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { seratMarkdown } from "@/editor/markdownLanguage";
import { MAX_SECTION_OPENERS, seratInlineSyntax } from "@/editor/mdExtensions";
import { calloutFences } from "@/editor/queryBlock";

const guarded = seratMarkdown().language.parser as MarkdownParser;
const unguarded = (commonmarkLanguage.parser as MarkdownParser).configure([
  GFM,
  { ...seratInlineSyntax, parseInline: seratInlineSyntax.parseInline!.filter((p) => p.name !== "SeratDepthGuard") },
]);

const nodes = (parser: MarkdownParser, text: string): string => {
  const out: string[] = [];
  parser.parse(text).iterate({ enter: (n) => void out.push(`${n.name} ${n.from} ${n.to}`) });
  return out.join("\n");
};

/** Every JSON string and Markdown file of the shared corpus. */
function corpus(): string[] {
  const root = resolve(__dirname, "../../../bench/compat");
  const out: string[] = [];
  const strings = (value: unknown): void => {
    if (typeof value === "string") out.push(value);
    else if (value && typeof value === "object") Object.values(value).forEach(strings);
  };
  for (const file of readdirSync(root, { recursive: true }) as string[]) {
    if (file.endsWith(".md")) out.push(readFileSync(resolve(root, file), "utf8"));
    else if (file.endsWith(".json")) strings(JSON.parse(readFileSync(resolve(root, file), "utf8")));
  }
  return out;
}

/** The shape of the latency harness's note (bench/editor-latency/tests/subject.ts), with denser paragraphs. */
const longNote = Array.from({ length: 5000 }, (_, i) =>
  i % 50 === 0 ? `## Section ${i}\n` : `Paragraph ${i} links [[Note ${i}]], [[Folder/Deep ${i}#Heading]] and *this* [one](u).`,
).join("\n");

const lines = (line: (i: number) => string, n: number) => Array.from({ length: n }, (_, i) => line(i)).join("\n");

describe("a section that is parsed as before", () => {
  it.each([
    ["the shared corpus", corpus()],
    ["a 5,000-line note", [longNote, longNote.replaceAll("\n", "\n\n")]],
    ["2,000 wikilinks in one paragraph", [lines((i) => `see [[Note ${i}]] and ![[pic ${i}.png]] [^${i}]`, 2000)]],
    ["a long dump of snake_case and sums", [lines((i) => `let a_${i}_b = c * d_ - 2 * e;`, 2000)]],
    ["exactly the limit", [`${"**a ".repeat(MAX_SECTION_OPENERS)}b${" a**".repeat(MAX_SECTION_OPENERS)}`]],
  ])("%s", (_, texts) => {
    expect(texts.length).toBeGreaterThan(0);
    for (const text of texts) expect(nodes(guarded, text)).toBe(nodes(unguarded, text));
  }, 60_000);
});

describe("a section too deep to parse", () => {
  const n = 30_000;
  it.each([
    ["bold", `${"**a ".repeat(n)}b${" a**".repeat(n)}`],
    ["underscores", `${"__a ".repeat(n)}b${" a__".repeat(n)}`],
    ["images", `${"![".repeat(n)}b${"](u)".repeat(n)}`],
    ["links in emphasis", `${"*[a ".repeat(n)}b${"](u)*".repeat(n)}`],
    ["strikethrough", `${"~~a ".repeat(n)}b${" a~~".repeat(n)}`],
    ["bold behind wikilink aliases", `${"[[x|**a ]] ".repeat(n)}b${" a**".repeat(n)}`],
  ])("is plain text: %s", (_, section) => {
    const text = `# Title\n\n${section}\n\n*after*`;
    const read = nodes(guarded, text);
    expect(read).toContain("ATXHeading1");
    expect(read).toContain("Emphasis");
    expect(read.split("\n").length).toBeLessThan(10);
  }, 60_000);
});

describe("fences of a deeply nested callout", () => {
  it("are found without recursion", () => {
    const text = `> [!note]\n> ${"- ".repeat(15_000)}x\n>\n> \`\`\`sq\n> TABLE a\n> \`\`\`\n`;
    const state = EditorState.create({ doc: text, extensions: [seratMarkdown()] });
    const tree = ensureSyntaxTree(state, text.length, 60_000)!;
    expect(calloutFences(state, tree.topNode.firstChild!).map((f) => f.text.trim())).toEqual(["TABLE a"]);
  }, 60_000);
});
