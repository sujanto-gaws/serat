// An `Image` of the editor's own tree, read as the Markdown reader reads it (task #459; FR-EDT-02; architecture.md
// §9.3, "Pictures"): its address and its alt text. Only the inline form `![alt](address)`: a reference waits for
// #437, and what CommonMark does not read as a picture is text.

import type { SyntaxNode } from "@lezer/common";

import { destination } from "@/editor/markdownText";
import { inlineTail } from "@/editor/linkDestination";
import { isLink } from "@/editor/linkDefinitions";
import { readLink } from "@/editor/linkText";

export interface Picture {
  /** As the Markdown reader hands it on: without `<>`, backslash escapes and entities, not decoded. */
  address: string;
  /** Without markers; empty where the author wrote none. */
  alt: string;
}

type Slice = (from: number, to: number) => string;

const MARKS = new Set(["EmphasisMark", "StrikethroughMark", "CodeMark", "LinkMark", "LinkLabel", "LinkTitle"]);

function textOf(slice: Slice, node: SyntaxNode, from: number, to: number): string {
  let out = "";
  let at = from;
  for (let child = node.firstChild; child; child = child.nextSibling) {
    if (child.from < from || child.to > to) continue;
    out += slice(at, child.from) + nodeText(slice, child);
    at = child.to;
  }
  return out + slice(at, to);
}

function nodeText(slice: Slice, node: SyntaxNode): string {
  const { name, from, to } = node;
  if (MARKS.has(name)) return "";
  if (name === "Escape" || name === "Entity") return destination(slice(from, to));
  if (name === "HardBreak" || name === "QuoteMark") return "";
  if (name === "SeratHighlight") return slice(from + 2, to - 2);
  if (name === "SeratWikiLink") {
    const link = readLink(slice(from + 2, to - 2));
    return link.display ?? link.target;
  }
  // A destination shows nothing; an address written bare is text.
  if (name === "URL") return node.parent && inlineTail(node.parent)?.url?.from === from ? "" : slice(from, to);
  // Brackets around text that is no link are text.
  if (name === "Link" && !isLink(node, slice, () => false)) {
    const marks = node.getChildren("LinkMark");
    return marks.length > 1 ? `[${textOf(slice, node, marks[0]!.to, marks[1]!.from)}]` : slice(from, to);
  }
  return textOf(slice, node, from, to);
}

/** The picture `node` writes, or null where it is not of the inline form. */
export function readPicture(slice: Slice, node: SyntaxNode): Picture | null {
  const tail = inlineTail(node);
  const [open, close] = node.getChildren("LinkMark");
  if (!tail || !open || !close) return null;
  let written = tail.url ? slice(tail.url.from, tail.url.to) : "";
  if (written.startsWith("<") && written.endsWith(">")) written = written.slice(1, -1);
  return { address: destination(written), alt: textOf(slice, node, open.to, close.from).replace(/\n/g, " ") };
}

/** Whether `node` stands in a table or a callout, where the live preview leaves a picture as written (the owner's
 * open question, FR-EDT-02): neither drawn nor looked up. */
export function inTableOrCallout(slice: Slice, node: SyntaxNode): boolean {
  for (let outer = node.parent; outer; outer = outer.parent) {
    if (outer.name === "Table") return true;
    // A callout's header is its first line; the marker and the type are at its start.
    if (outer.name === "Blockquote" && /^>\s?\[![\w-]+\]/.test(slice(outer.from, Math.min(outer.to, outer.from + 200)))) return true;
  }
  return false;
}
