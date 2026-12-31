// The one renderer of inline Markdown in drawn widgets: table cells and callout titles and bodies (tasks #448,
// #439; FR-EDT-02; T-09; NFR-PRF-02). It reads the text with the editor's own parser, so that a cell is
// formatted as a paragraph is: bold, italics, strikethrough, highlight, inline code, and the links of
// `follow.ts`. Everything is built as elements and text nodes: nothing from a note is read as HTML, and
// whatever the list here does not name stays as written. It runs when a widget is drawn, never on a keystroke
// elsewhere.

import type { EditorView } from "@codemirror/view";
import type { SyntaxNode, Tree } from "@lezer/common";

import { readAddress } from "@/editor/address";
import { destination, followHost, widgetLink, type FollowHost, type LinkRef } from "@/editor/follow";
import { parseLinkInner } from "@/editor/linkState";
import { seratMarkdown } from "@/editor/markdownLanguage";

const parser = seratMarkdown().language.parser;

/** A table is drawn again each time the caret leaves it: its cells' trees are kept, the oldest given up. */
const trees = new Map<string, Tree>();
const KEPT = 20_000;

function read(text: string): Tree {
  let tree = trees.get(text);
  if (!tree) {
    tree = parser.parse(text);
    if (trees.size >= KEPT) trees.delete(trees.keys().next().value!);
    trees.set(text, tree);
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
}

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
      return appendText(element(parent, "code", "serat-code"), d.cell ? code.replace(/\\\|/g, "|") : code);
    }
    case "SeratHighlight":
      // One flat node, as in the editor's text: what is between the `==` is not read further.
      return appendText(element(parent, "mark", "serat-highlight"), source.slice(2, -2));
    case "SeratWikiLink": {
      if (!d.view || !d.host) return appendText(parent, source);
      const link = parseLinkInner(source.slice(2, -2));
      const ref: LinkRef = { kind: "wiki", target: link.target, isEmbed: false };
      const a = widgetLink(d.view, d.host, d.root, ref, source);
      a.textContent = link.display ?? link.target;
      return void parent.appendChild(a);
    }
    // Shown as written: an image, an embed, and `^id` or `key::`, which are never hidden.
    case "Image":
    case "SeratEmbed":
      return appendText(parent, source);
    case "Link":
    case "Autolink":
    case "URL": {
      const url = name === "URL" ? node : node.getChild("URL");
      if (!url) return appendRange(d, parent, node, from, to); // `[text]` alone
      const address = destination(d.text.slice(url.from, url.to));
      // A Markdown link to a note stays as written (#437).
      if (!d.view || !d.host || readAddress(address).kind === "path") return appendText(parent, source);
      const a = widgetLink(d.view, d.host, d.root, { kind: "url", address }, source);
      const marks = node.getChildren("LinkMark");
      if (name === "Link" && marks.length > 1) appendRange(d, a, node, marks[0]!.to, marks[1]!.from);
      else a.textContent = d.text.slice(url.from, url.to);
      return void parent.appendChild(a);
    }
    default:
      return appendRange(d, parent, node, from, to);
  }
}

/**
 * Appends `text`, one table cell or one part of a callout, to `parent`, drawn as it is in a paragraph. `root` is
 * the widget, whose place in the note a link asks at the moment of a gesture.
 */
export function appendInline(parent: Node, text: string, view: EditorView | undefined, root: HTMLElement, cell = false): void {
  if (!MARKUP.test(text)) return appendText(parent, text);
  const d: Drawing = { text, cell, view, host: view?.state.facet(followHost) ?? null, root };
  appendRange(d, parent, read(text).topNode, 0, text.length);
}
