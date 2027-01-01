// The one renderer of inline Markdown in drawn widgets: table cells and callout titles and bodies (tasks #448,
// #439; FR-EDT-02 v1.35; T-09; NFR-PRF-02). It reads the text with the editor's own parser and draws bold,
// italics, strikethrough, highlight, inline code and links, mostly as a paragraph shows them. Where it differs:
// an image (embedded or not) and `[^1]` stay as written; an escaped character loses its backslash; an embed that
// is no image is its alias or target; a link inside a link's label is text. Everything is built as elements and
// text nodes: nothing from a note is read as HTML, and what is not named here stays as written. It runs when a
// widget is drawn, never on a keystroke elsewhere.

import type { EditorView } from "@codemirror/view";
import type { SyntaxNode, Tree } from "@lezer/common";

import { isImageTarget } from "@/editor/assetUrl";
import { followHost, widgetLink, type FollowHost, type LinkRef } from "@/editor/follow";
import { isLink } from "@/editor/linkDefinitions";
import { destinationNode } from "@/editor/linkDestination";
import { parseLinkInner } from "@/editor/linkState";
import { destination } from "@/editor/markdownText";
import { seratMarkdown } from "@/editor/markdownLanguage";

const parser = seratMarkdown().language.parser;

/** A table is drawn again each time the caret leaves it: its cells' trees are kept, the oldest given up once
 * their texts pass this many characters. */
const trees = new Map<string, Tree>();
const KEPT_CHARS = 1_000_000;
let kept = 0;

function read(text: string): Tree {
  let tree = trees.get(text);
  if (!tree) {
    tree = parser.parse(text);
    trees.set(text, tree);
    kept += text.length;
    for (const oldest of trees.keys()) {
      if (kept <= KEPT_CHARS) break;
      trees.delete(oldest);
      kept -= oldest.length;
    }
  }
  return tree;
}

/** Text without any of these holds nothing to draw. */
const MARKUP = /[*_~=`\\[<]|:\/\/|www\.|@| {2}\n/;

/** The element of each wrapping node, with the class the paragraph's text has (livePreview.css). */
const WRAPPERS: Record<string, [keyof HTMLElementTagNameMap, string]> = {
  StrongEmphasis: ["strong", "serat-strong"],
  Emphasis: ["em", "serat-em"],
  Strikethrough: ["del", "serat-strike"],
};
const MARKS = new Set(["EmphasisMark", "StrikethroughMark"]);

interface Drawing {
  text: string;
  /** A table cell, where `\|` is a bar, in a code span too. */
  cell: boolean;
  view: EditorView | undefined;
  host: FollowHost | null;
  root: HTMLElement;
  /** The labels the note defines (`linkDefinitions.ts`). */
  defined: ReadonlySet<string>;
  /** Inside a link's label: formatting only, so that one click never follows two links. */
  inLink: boolean;
}

/** A cell's `\|` where the parser does not read it: in code, a highlight and a bare address. */
const unbar = (d: Drawing, text: string): string => (d.cell ? text.replace(/\\\|/g, "|") : text);

/** Text, its line ends as `<br>`. */
function appendText(parent: Node, text: string): void {
  text.split("\n").forEach((line, index) => {
    if (index > 0) parent.appendChild(document.createElement("br"));
    if (line !== "") parent.appendChild(document.createTextNode(line));
  });
}

function element(parent: Node, tag: string, className: string): HTMLElement {
  const made = document.createElement(tag);
  made.className = className;
  parent.appendChild(made);
  return made;
}

/** Draws `[from, to)` of the text into `parent`: what `node`'s children make of it, the rest as it is. */
function appendRange(d: Drawing, parent: Node, node: SyntaxNode, from: number, to: number): void {
  let at = from;
  for (let child = node.firstChild; child; child = child.nextSibling) {
    if (child.from < from || child.to > to) continue;
    if (child.from > at) appendText(parent, d.text.slice(at, child.from));
    appendNode(d, parent, child);
    at = child.to;
  }
  if (to > at) appendText(parent, d.text.slice(at, to));
}

function appendNode(d: Drawing, parent: Node, node: SyntaxNode): void {
  const { name, from, to } = node;
  const source = d.text.slice(from, to);
  const wrapper = WRAPPERS[name];
  if (wrapper) return appendRange(d, element(parent, ...wrapper), node, from, to);
  if (MARKS.has(name)) return;
  switch (name) {
    case "Escape":
      return appendText(parent, source.slice(1));
    case "HardBreak":
      return void parent.appendChild(document.createElement("br"));
    case "InlineCode": {
      const marks = node.getChildren("CodeMark");
      const code = marks.length > 1 ? d.text.slice(marks[0]!.to, marks[marks.length - 1]!.from) : source;
      return appendText(element(parent, "code", "serat-code"), unbar(d, code));
    }
    case "SeratHighlight":
      // One flat node, as in the editor's text: what is between the `==` is not read further.
      return appendText(element(parent, "mark", "serat-highlight"), unbar(d, source.slice(2, -2)));
    // `[[..]]`, and `![[..]]` of something that is no image: followed as a link (FR-EDT-03).
    case "SeratWikiLink":
    case "SeratEmbed": {
      const isEmbed = name === "SeratEmbed";
      const link = parseLinkInner(source.slice(isEmbed ? 3 : 2, -2));
      if (!d.view || !d.host || (isEmbed && isImageTarget(link.note))) return appendText(parent, source);
      const shown = link.display ?? link.target;
      // A blank label would draw a link with nothing to see that still takes the focus.
      if (shown.trim() === "") return appendText(parent, source);
      if (d.inLink) return appendText(parent, shown);
      const ref: LinkRef = { kind: "wiki", target: link.target, isEmbed };
      const a = widgetLink(d.view, d.host, d.root, ref, source);
      a.textContent = shown;
      return void parent.appendChild(a);
    }
    // Shown as written: an image, and `^id` or `key::`, which are never hidden.
    case "Image":
      return appendText(parent, source);
    case "Link":
    case "Autolink":
    case "URL": {
      // `[x]`, `[sic]`: text, brackets and all, with whatever stands between them.
      if (name === "Link" && !isLink(node, (f, t) => d.text.slice(f, t), (label) => d.defined.has(label))) {
        return appendRange(d, parent, node, from, to);
      }
      const url = name === "URL" ? node : destinationNode(node);
      const marks = node.getChildren("LinkMark");
      if (name === "Link" && d.text.slice(marks[0]!.to, marks[1]!.from).trim() === "") return appendText(parent, source);
      const label = (into: Node): void => {
        if (name === "Link") appendRange({ ...d, inLink: true }, into, node, marks[0]!.to, marks[1]!.from);
        else appendText(into, unbar(d, url ? d.text.slice(url.from, url.to) : source));
      };
      // A reference link shows its text and, as in a paragraph, is not followed; neither is `[a]()`.
      if (!url || !d.view || !d.host || d.inLink) return label(parent);
      const address = destination(unbar(d, d.text.slice(url.from, url.to)));
      const a = widgetLink(d.view, d.host, d.root, { kind: "url", address }, source);
      label(a);
      return void parent.appendChild(a);
    }
    default:
      return appendRange(d, parent, node, from, to);
  }
}

const NONE: ReadonlySet<string> = new Set();

/**
 * Appends `text`, one table cell or one part of a callout, to `parent`, drawn as it is in a paragraph. `root` is
 * the widget, whose place in the note a link asks at the moment of a gesture.
 */
export function appendInline(
  parent: Node,
  text: string,
  view: EditorView | undefined,
  root: HTMLElement,
  { cell = false, defined = NONE }: { cell?: boolean; defined?: ReadonlySet<string> } = {},
): void {
  if (!MARKUP.test(text)) return appendText(parent, text);
  const d: Drawing = {
    text,
    cell,
    view,
    host: view?.state.facet(followHost) ?? null,
    root,
    defined,
    inLink: false,
  };
  appendRange(d, parent, read(text).topNode, 0, text.length);
}
