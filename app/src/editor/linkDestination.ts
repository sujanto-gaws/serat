// Which `URL` of a Markdown link or image is its destination (#439, #457; FR-EDT-02, FR-EDT-03, NFR-SEC-01). An
// address in the label is a `URL` node too, and the parser gives it first: `[www.a](https://b)` goes to `b`.

import type { SyntaxNode } from "@lezer/common";

/**
 * What follows the closing `]` of an inline `[..](..)` or `![..](..)`: its destination, which `()` has none of.
 * Null where the link is not of that form. Read from the end, so that a label of many addresses costs nothing
 * more for each.
 */
export function inlineTail(link: SyntaxNode): { url: SyntaxNode | null } | null {
  let node = link.lastChild;
  if (node?.name !== "LinkMark") return null;
  node = node.prevSibling;
  if (node?.name === "LinkTitle") node = node.prevSibling;
  const url = node?.name === "URL" ? node : null;
  const open = url ? url.prevSibling : node;
  // `](`: two marks side by side. `[address]` has the address between its two.
  return open?.name === "LinkMark" && open.prevSibling?.name === "LinkMark" ? { url } : null;
}

/** The destination of a `Link`, `Image` or `Autolink`: the `URL` after the closing `]`. Null for `[text]` alone,
 * a reference, and `[text]()`. */
export function destinationNode(link: SyntaxNode): SyntaxNode | null {
  if (link.name === "Autolink") return link.getChild("URL");
  return inlineTail(link)?.url ?? null;
}

/** Whether `node` stands in the label of a `[..](..)`, at any depth: an address there is the label's text. */
export function inInlineLabel(node: SyntaxNode): boolean {
  for (let outer = node.parent; outer; outer = outer.parent) {
    if (outer.name !== "Link") continue;
    const tail = inlineTail(outer);
    if (tail && tail.url?.from !== node.from) return true;
  }
  return false;
}
