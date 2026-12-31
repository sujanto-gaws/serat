// Task #436 (FR-EDT-03, FR-NAV-04, NFR-CMP-01; architecture.md §9.3, "Ruling (task #436)"): Serat writes a link
// only if its own reader reads it back as that file. The cases are bench/compat/corpus/link-writing.json, which
// serat-parse and serat-index check as well.

import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it, vi } from "vitest";

import { reachOf } from "@/editor/linkReach";
import { refusalLine } from "@/editor/linkRefusal";
import { LinkResolver } from "@/editor/linkResolver";
import { headingRefusal, linkMarkup, linkName, readLink, writeLink, type LinkFile } from "@/editor/linkText";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

interface Case {
  name: string;
  files: string[];
  file: string;
  alias?: string;
  heading?: string;
  block?: string;
  table?: boolean;
  written: string | null;
  link: { embed: boolean; note: string; heading: string | null; block: string | null; alias: string | null } | null;
  reason: string | null;
}

const CASES = (
  JSON.parse(readFileSync(resolve(__dirname, "../../../bench/compat/corpus/link-writing.json"), "utf8")) as { cases: Case[] }
).cases;

const fold = (text: string) => text.toLowerCase();

/** The resolver's rule: exact path, path plus `.md`, file name, file name plus `.md`; shortest, then binary. */
function named(files: readonly string[], target: string): string | null {
  const t = fold(target);
  const hits = files.filter((path) => {
    const p = fold(path);
    const n = p.slice(p.lastIndexOf("/") + 1);
    return p === t || p === `${t}.md` || (!t.includes("/") && (n === t || n === `${t}.md`));
  });
  return hits.sort((a, b) => a.length - b.length || (a < b ? -1 : 1))[0] ?? null;
}

/** `resolve_links` over `files`; before the index is ready, the tree answers and knows notes only. */
function resolverOver(files: readonly string[], via: "index" | "tree" = "index") {
  const resolveLinks = vi.fn(async ({ targets }: { targets: string[] }): Promise<LinkResolution[]> => {
    const known = via === "tree" ? files.filter((f) => f.endsWith(".md")) : files;
    return targets.map((target) => ({ target, path: named(known, target), subpath_found: null, via }));
  });
  const ipc = { resolveLinks, onIndexChanged: async () => () => undefined } as unknown as LinkIpcAdapter;
  return { resolver: new LinkResolver(ipc), resolveLinks };
}

const fileOf = (path: string): LinkFile => ({ path, note: path.endsWith(".md") });

describe("the shared list of what is written", () => {
  it.each(CASES.map((c) => [c.name, c] as const))("%s", async (_, c) => {
    const file = fileOf(c.file);
    const [reaches] = await reachOf(resolverOver(c.files).resolver, "src.md", [file]);
    if (c.heading !== undefined) {
      const refused = headingRefusal(c.heading);
      expect(refused?.reason ?? null).toBe(c.reason);
      if (!refused) expect(c.written).toBe(`[[Note#${c.heading}]]`);
    } else if (c.block !== undefined) {
      expect(c.written).toBe(`[[Note#^${c.block}]]`);
    } else {
      const out = writeLink(file, { alias: c.alias, inTable: c.table }, reaches);
      expect("inner" in out ? linkMarkup(out.inner, file) : null).toBe(c.written);
      expect("refused" in out ? out.refused.reason : null).toBe(c.reason);
    }
    if (c.written === null) return;
    const read = readLink(c.written.replace(/^!?\[\[|\]\]$/g, ""));
    expect(c.written.startsWith("!")).toBe(c.link!.embed);
    expect(read.note).toBe(c.link!.note);
    expect(read.display).toBe(c.link!.alias);
    expect(read.subpath).toBe(c.link!.block ? `^${c.link!.block}` : c.link!.heading);
    expect(named(c.files, read.note)).toBe(c.file);
  });
});

describe("asking which form reaches the file", () => {
  it("asks once when the first form is right, and twice when it names another file", async () => {
    const files = ["a.md", "n.md", "d/n.md"];
    const first = resolverOver(files);
    await reachOf(first.resolver, "src.md", [fileOf("a.md"), fileOf("n.md")]);
    expect(first.resolveLinks).toHaveBeenCalledTimes(1);
    const second = resolverOver(files);
    await reachOf(second.resolver, "src.md", [fileOf("a.md"), fileOf("d/n.md")]);
    expect(second.resolveLinks.mock.calls.map(([args]) => args.targets)).toEqual([["a", "n"], ["n.md", "d/n", "d/n.md"]]);
  });

  it("before the index is ready, writes an attachment in a folder with its whole path", async () => {
    const file = fileOf("img/pic.png");
    const [reaches] = await reachOf(resolverOver(["img/pic.png"], "tree").resolver, "src.md", [file]);
    expect(writeLink(file, {}, reaches)).toEqual({ inner: "img/pic.png" });
  });

  it("writes nothing when the index cannot say", async () => {
    const [reaches] = await reachOf(resolverOver([]).resolver, "src.md", [fileOf("gone.md")]);
    expect(writeLink(fileOf("gone.md"), {}, reaches)).toMatchObject({ refused: { cause: "unconfirmed" } });
  });
});

describe("the strip's line", () => {
  const line = (path: string) => {
    const out = writeLink(fileOf(path));
    return "refused" in out ? refusalLine(out.refused, linkName(fileOf(path))) : null;
  };

  it("names the file and what to do, by what stands in the way", () => {
    expect(line("C# notes.md")).toBe("\u201CC# notes\u201D cannot be linked: # in the name. Rename it outside Serat to link to it.");
    expect(line("C#/n^.md")).toContain("^ in the name");
    expect(refusalLine({ reason: "# in a folder's name", cause: "folder" }, "n")).toContain("Rename the folder outside Serat to link to it.");
    expect(refusalLine(headingRefusal("^top")!, "^top")).toContain("heading starts with ^. Change the heading to link to it.");
  });

  it("cuts a long name and escapes one that could mislead", () => {
    expect(line(`${"x".repeat(60)}#.md`)).toContain(`\u201C${"x".repeat(40)}\u2026\u201D`);
    expect(line("a\u202Eb#.md")).not.toContain("\u202E");
  });
});

describe("one writer", () => {
  /** The writer; a view that shows a link as text; a reader that looks for `[[`. None writes one into a note. */
  const ALLOWED = ["editor/linkText.ts", "editor/queryRender.ts", "overlays/headingTarget.ts"];

  it("no other shipped file builds a string that starts a link", () => {
    const src = resolve(__dirname, "..");
    const shipped = (readdirSync(src, { recursive: true }) as string[])
      .map((f) => f.replaceAll("\\", "/"))
      .filter((f) => /\.(ts|vue)$/.test(f) && !/\.test\.|__|(^|\/)testing?\//.test(f) && !ALLOWED.includes(f));
    expect(shipped.length).toBeGreaterThan(50);
    const builds = /["'`]!?\[\[(?!:)/;
    const code = (text: string) => text.replace(/\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->|(?<![:\\])\/\/.*$/gm, "");
    expect(shipped.filter((f) => builds.test(code(readFileSync(resolve(src, f), "utf8"))))).toEqual([]);
  });
});
