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
import { countSection, MAX_SECTION_MARKS, MAX_SECTION_OPENERS, seratInlineSyntax } from "@/editor/mdExtensions";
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
    ["1,600 lines of wikilinks in one paragraph", [lines((i) => `see [[Note ${i}]] and ![[pic ${i}.png]] [^${i}]`, 1600)]],
    ["a long dump of snake_case and sums", [lines((i) => `let a_${i}_b = c * d_ - 2 * e;`, 1000)]],
    ["exactly the limit", [`${"**a ".repeat(MAX_SECTION_OPENERS)}b${" a**".repeat(MAX_SECTION_OPENERS)}`, `${"a* ".repeat(MAX_SECTION_MARKS)}b`]],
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
    ["one run of stars on each side", `${"*".repeat(40_000)}a${"*".repeat(40_000)}`],
    ["closing marks alone", "a* ".repeat(20_000)],
    ["brackets that close nothing", "a` ] ".repeat(MAX_SECTION_MARKS + 1)],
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

describe("the limits", () => {
  const plain = (text: string) => nodes(guarded, text).split("\n").length === 2; // Document and Paragraph

  it("counts a run of stars as half its length", () => {
    const run = (n: number) => `${"x".repeat(1000)} ${"*".repeat(n)}a`;
    expect(nodes(guarded, `${run(2 * MAX_SECTION_OPENERS - 2)} *b*`)).toContain("Emphasis");
    expect(plain(`${run(2 * MAX_SECTION_OPENERS + 1)} *b*`)).toBe(true);
  });

  it("counts closing marks and ] apart from the openers", () => {
    expect(plain(`${"a* ".repeat(MAX_SECTION_MARKS - 1)}*b*`)).toBe(true);
    expect(nodes(guarded, `${"a* ".repeat(MAX_SECTION_MARKS - 2)}*b*`)).toContain("Emphasis");
  });

  it("a long run that opens nothing costs no more than it is long", () => {
    for (const mark of ["*", "~"]) {
      const before = performance.now();
      guarded.parse(`a ${mark.repeat(200_000)} x`);
      expect(performance.now() - before, mark).toBeLessThan(2000);
    }
  }, 30_000);
});

describe("a complete link is one closing mark and no opener", () => {
  const plain = (text: string) => nodes(guarded, text).split("\n").length === 2; // Document and Paragraph

  it("a `[[` that a code span swallows is still bounded", () => {
    expect(plain("`[[`a]] ".repeat(20_000))).toBe(true);
  });

  it("`![^x]` is an image, whose bracket opens", () => {
    expect(plain(`${"![^`]` ".repeat(1100)}${"](u)".repeat(1100)}`)).toBe(true);
  });

  it("marks inside a link count as they stand: a `_` inside a name opens nothing", () => {
    const text = "[[2026_01_02_note]] ".repeat(1000);
    expect(plain(text)).toBe(false);
    expect(nodes(guarded, text).match(/SeratWikiLink /g)).toHaveLength(1000);
  });

  // Against what really reaches the parser: probes where the delimiter parsers of @lezer/markdown stand, so they
  // see only what nothing before those has taken. No opener may be missed, nor more than twice the marks counted.
  it("never misses an opener, and at most half the closing marks (random texts, fixed seed)", () => {
    let openers = 0;
    let marks = 0;
    let ends = new Set<number>();
    const punct = /[\p{P}\p{S}]/u;
    const probed = unguarded.configure({
      parseInline: [
        {
          name: "ProbeRuns",
          before: "Emphasis",
          parse(cx, next, pos) {
            if (next !== 42 && next !== 95 && next !== 126) return -1;
            let to = pos + 1;
            while (cx.char(to) === next) to += 1;
            if (ends.has(to)) return -1;
            ends.add(to);
            marks += 1;
            const before = cx.slice(Math.max(cx.offset, pos - 1), pos);
            const after = cx.slice(to, Math.min(cx.end, to + 1));
            const space = (c: string) => c === "" || /\s/.test(c);
            const left = !space(after) && (!punct.test(after) || space(before) || punct.test(before));
            const right = !space(before) && (!punct.test(before) || space(after) || punct.test(after));
            if (next === 126 && to - pos < 2) return -1; // no strikethrough
            if (left && (next !== 95 || !right || punct.test(before))) openers += Math.ceil((to - pos) / 2);
            return -1;
          },
        },
        {
          name: "ProbeBrackets",
          before: "Link",
          parse(cx, next, pos) {
            if (next === 91 || (next === 33 && cx.char(pos + 1) === 91)) openers += 1;
            if (next === 93) marks += 1;
            return -1;
          },
        },
      ],
    });
    const pieces = [..."[]*_~`!^\\()a1. =", "[[", "]]", "[^", "![", "**", "~~", '<a b="', '">', "==", "www.a.b/", "http://x.y/"];
    let seed = 398;
    const random = (n: number) => {
      seed = (seed + 0x6d2b79f5) | 0;
      let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return (((t ^ (t >>> 14)) >>> 0) % n);
    };
    const wrong: string[] = [];
    for (let i = 0; i < 20_000; i += 1) {
      const text = `a ${Array.from({ length: 1 + random(16) }, () => pieces[random(pieces.length)]).join("")}`;
      openers = 0;
      marks = 0;
      ends = new Set();
      probed.parse(text);
      const counted = countSection(text);
      if (openers > counted.openers || marks > 2 * counted.marks) wrong.push(`${JSON.stringify(text)} real ${openers}/${marks} counted ${counted.openers}/${counted.marks}`);
    }
    expect(wrong.slice(0, 5)).toEqual([]);
  }, 60_000);

  it("counts a long line without breaks in time", () => {
    for (const piece of ["[[", "[^", "[[a", "[^a", "\\[[a]]", "[[a]]", "*", "_", "a_", "~", " ~~"]) {
      const text = piece.repeat(Math.ceil(400_000 / piece.length));
      const before = performance.now();
      countSection(text);
      expect(performance.now() - before, piece).toBeLessThan(2000);
    }
  }, 60_000);
});
