// The editor's and the split preview's side of the list they share with the index (tasks #414, #415; FR-NAV-01,
// FR-EDT-02, NFR-CMP-01). `crates/serat-parse/tests/link_reading.rs` reads the same file.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { innerOfLinkNode } from "@/editor/linkState";
import { readLink, type ParsedLink } from "@/editor/linkText";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { renderMarkdownToFragment } from "@/editor/preview";

interface Read {
  embed: boolean;
  note: string;
  heading: string | null;
  block: string | null;
  alias: string | null;
}
interface Case {
  name: string;
  text: string;
  links: Read[];
  editor?: Read[];
  preview?: Read[];
  why?: string;
}

const { cases } = JSON.parse(
  readFileSync(resolve(__dirname, "../../../bench/compat/corpus/link-reading.json"), "utf8"),
) as { cases: Case[] };

const shape = (embed: boolean, { note, subpath, display }: ParsedLink): Read => ({
  embed,
  note,
  heading: subpath !== null && !subpath.startsWith("^") ? subpath : null,
  block: subpath?.startsWith("^") ? subpath.slice(1) : null,
  alias: display,
});

function editorReads(text: string): Read[] {
  const doc = text.replace(/\r\n?/g, "\n"); // as the editor holds it
  const found: Read[] = [];
  seratMarkdown()
    .language.parser.parse(doc)
    .iterate({
      enter: (node) => {
        if (node.name !== "SeratWikiLink" && node.name !== "SeratEmbed") return;
        const inner = innerOfLinkNode(doc.slice(node.from, node.to))!;
        found.push(shape(node.name === "SeratEmbed", readLink(inner)));
      },
    });
  return found;
}

/** The preview marks a link with its target alone, and shows the display text or else that. */
async function previewReads(text: string) {
  const fragment = await renderMarkdownToFragment(text);
  return [...fragment.querySelectorAll("[data-wikilink], [data-embed-placeholder]")].map((element) => {
    const embed = element.hasAttribute("data-embed-placeholder");
    const target = decodeURIComponent(element.getAttribute(embed ? "data-embed-placeholder" : "data-wikilink")!);
    return { embed, target, shown: embed ? null : element.textContent };
  });
}

/** What the preview would give for a reading of the list's shape. */
const previewed = (links: Read[]) =>
  links.map(({ embed, note, heading, block, alias }) => {
    const target = heading !== null ? `${note}#${heading}` : block !== null ? `${note}#^${block}` : note;
    return { embed, target: target.trim(), shown: embed ? null : (alias ?? target.trim()) };
  });

/** A target written `a^x` is the same link as `a#^x`: the list cannot tell which was written. */
const sameForm = (read: { embed: boolean; target: string; shown: string | null }) => {
  const written = readLink(read.target);
  const target = written.subpath?.startsWith("^") ? `${written.note}#${written.subpath}` : read.target;
  return { ...read, target, shown: read.shown === read.target ? target : read.shown };
};

describe("the editor's parser reads the shared list", () => {
  it.each(cases)("$name", ({ text, links, editor }) => {
    expect(editorReads(text)).toEqual(editor ?? links);
  });
});

describe("the split preview reads the shared list", () => {
  it.each(cases)("$name", async ({ text, links, preview }) => {
    expect((await previewReads(text)).map(sameForm)).toEqual(previewed(preview ?? links));
  });
});

describe("a difference is written down", () => {
  it.each(cases.filter((c) => c.editor || c.preview))("$name", ({ why }) => {
    expect(why).toBeTruthy();
  });
});
