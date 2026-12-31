// Which `URL` of a Markdown link or image is its destination (#439, #457; FR-EDT-02, FR-EDT-03, NFR-SEC-01). An
// address in the label is a `URL` node too, and the parser gives it first: `[www.a](https://b)` goes to `b`.

import type { SyntaxNode } from "@lezer/common";

/** The destination of a `Link`, `Image` or `Autolink`: the `URL` after the closing `]`. Null for `[text]` alone,
 * a reference, and `[text]()`. */
export function destinationNode(link: SyntaxNode): SyntaxNode | null {
  if (link.name === "Autolink") return link.getChild("URL");
  const close = link.getChildren("LinkMark")[1];
  return (close && link.getChildren("URL").find((url) => url.from >= close.to)) || null;
}
