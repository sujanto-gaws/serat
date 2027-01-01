// architecture.md §9.3, "Decorations": "Custom inline extensions for what
// Lezer lacks: footnotes, [[wikilink]], ![[embed]], ^block-id, key:: value,
// and ==highlight==." `@codemirror/lang-markdown` + `@lezer/markdown`'s GFM
// bundle cover tables, task lists, strikethrough and autolinks; this module
// is the rest.
//
// Each construct is one flat node — `SeratWikiLink`, `SeratEmbed`,
// `SeratHighlight`, `SeratBlockRef`, `SeratFootnoteRef` —
// spanning its markers and content together, rather than a tree of marker
// + content child nodes. `reveal.ts`'s decorator derives which characters
// within a node's span are "marker" characters from the construct's own
// fixed shape (`[[`/`]]`, `==`/`==`, a leading `^`) at
// decoration time, which keeps this grammar small: one node type is enough
// information for the reveal rule to hide exactly the marker runs, and
// nesting more structure than the reveal rule needs would only be overhead
// here.

import { styleTags, Tag, tags } from "@lezer/highlight";
import type { InlineContext, InlineParser, MarkdownConfig } from "@lezer/markdown";

import { closeOfLink } from "@/editor/linkText";

const CH_BANG = 33; // '!'
const CH_LBRACKET = 91; // '['
const CH_RBRACKET = 93; // ']'
const FIELD_OPEN = /^\[[A-Za-z_][\w-]*::/;
const CH_CARET = 94; // '^'
const CH_EQUALS = 61; // '='

/**
 * The limits past which a section (a paragraph, heading or table cell) is left as plain text in the editor (#398;
 * NFR-REL-01, NFR-PRF-02; architecture.md §9.3). @lezer/markdown builds nested emphasis, links and images by
 * recursion, and a few thousand levels overflow the stack; openers bound the depth. Closing marks cost it time
 * that grows with their square. How deep a stack goes varies with the engine and what is on it already (Node
 * failed from about 3,000 levels in one run and parsed 10,000 in another); the webviews are not measured.
 */
export const MAX_SECTION_OPENERS = 1000;
export const MAX_SECTION_MARKS = 5000;

/** A `[`, or a run that may open emphasis or strikethrough (one that a space follows cannot, nor `_` inside a
 * word). A run is matched from its start only, else a long run that fails is tried again from each of its marks. */
const OPENER = /\[|(?<!\*)\*+(?=[^\s*])|(?<![\p{L}\p{N}_])_+(?=[^\s_])|(?<!~)~~+(?=[^\s~])/gu;
/** A complete `[[wikilink]]` or `[^footnote]`: the parsers below take it whole, so its brackets never nest. It is
 * not one after a backslash, and `![^x]` is an image. */
const WHOLE = /(?<!\\)\[\[([^[\]\n]+)\]\]|(?<![\\!])\[\^([^\s[\]]+)\]/g;
/** A run of delimiters, opening or closing, or a `]`. */
const MARK = /\*+|_+|~+|\]/g;

/**
 * What a section's `text` counts towards the two limits; a count is not taken further once it is over its limit.
 * A whole link's brackets are one closing mark and no opener: what comes before may swallow its `[[`, and its `]]`
 * then reaches the parser after all. The `.` left in front keeps a `_` or `*` beside it judged as it stands.
 */
export function countSection(text: string): { openers: number; marks: number } {
  const rest = text.replace(WHOLE, ".$1$2]");
  let openers = 0;
  for (const [found] of rest.matchAll(OPENER)) {
    openers += Math.ceil(found.length / 2); // two marks of a run make one level
    if (openers > MAX_SECTION_OPENERS) break;
  }
  let marks = 0;
  for (const _ of rest.matchAll(MARK)) if (++marks > MAX_SECTION_MARKS) break;
  return { openers, marks };
}

function tooMuchToParse(text: string): boolean {
  if (text.length <= MAX_SECTION_OPENERS) return false;
  const { openers, marks } = countSection(text);
  return openers > MAX_SECTION_OPENERS || marks > MAX_SECTION_MARKS;
}

/** Must run first: at the start of a section that is too deep it takes the whole of it, as text. */
const depthGuard: InlineParser = {
  name: "SeratDepthGuard",
  before: "Escape",
  parse(cx: InlineContext, _next: number, pos: number): number {
    return pos === cx.offset && tooMuchToParse(cx.text) ? cx.end : -1;
  },
};

/** `[[target]]` and `![[target]]` (FR-EDT-03: links and embeds). Runs before
 * the standard `Image`/`Link` parsers so `![[` is never mistaken for the
 * start of a Markdown image. */
const wikiLinkAndEmbed: InlineParser = {
  name: "SeratWikiLinkEmbed",
  // Ahead of every standard parser, not only "Image": the standard "Link"
  // parser also triggers on a bare `[` and — task #40's investigation found
  // this the hard way — happily claims the *inner* `[Note Name]` of a
  // `[[Note Name]]` wikilink as an ordinary link before this parser ever
  // gets a look, if this only ran "before Image". Running first means
  // nothing else ever sees the leading `[`/`![[` of one of these
  // constructs.
  before: "Escape",
  parse(cx: InlineContext, next: number, pos: number): number {
    const isEmbed = next === CH_BANG;
    const bracketStart = isEmbed ? pos + 1 : pos;
    if (cx.char(bracketStart) !== CH_LBRACKET || cx.char(bracketStart + 1) !== CH_LBRACKET) {
      return -1;
    }
    const contentStart = bracketStart + 2;
    // A `[` before the `]]` means no link here, as the index reads it (#415).
    const closeRel = closeOfLink(cx.text, contentStart - cx.offset);
    if (closeRel < 0) {
      return -1;
    }
    const end = cx.offset + closeRel + 2;
    // A bare `[[]]`/`![[]]` (no target) is not a link worth rendering
    // specially — leave it as plain text for the standard parsers.
    if (end - 2 === contentStart) {
      return -1;
    }
    return cx.addElement(cx.elt(isEmbed ? "SeratEmbed" : "SeratWikiLink", pos, end));
  },
};

/** `==highlighted text==`. */
const highlight: InlineParser = {
  name: "SeratHighlight",
  parse(cx: InlineContext, next: number, pos: number): number {
    if (next !== CH_EQUALS || cx.char(pos + 1) !== CH_EQUALS) {
      return -1;
    }
    const contentStart = pos + 2;
    const closeRel = cx.text.indexOf("==", contentStart - cx.offset);
    if (closeRel < 0) {
      return -1;
    }
    const end = cx.offset + closeRel + 2;
    if (end - 2 === contentStart) {
      return -1; // "====" — nothing between the delimiters
    }
    return cx.addElement(cx.elt("SeratHighlight", pos, end));
  },
};

/** `^block-id`, only when it is the rest of the block (a block reference
 * always sits at the end of the paragraph/line it marks, per Obsidian's own
 * convention) — components.md §3: "always visible (never hidden by the
 * reveal rule — they are structurally load-bearing, not typographic
 * decoration)", so `reveal.ts` must be able to tell this node apart from
 * the ones that *do* hide, which its distinct node name does. */
const blockRef: InlineParser = {
  name: "SeratBlockRef",
  parse(cx: InlineContext, next: number, pos: number): number {
    if (next !== CH_CARET) {
      return -1;
    }
    const localStart = pos - cx.offset;
    const rest = cx.text.slice(localStart + 1);
    const match = /^[a-zA-Z0-9-]+/.exec(rest);
    if (!match) {
      return -1;
    }
    const idEndLocal = localStart + 1 + match[0].length;
    if (cx.text.slice(idEndLocal).trim().length > 0) {
      return -1; // not at the end of the block — not a block reference
    }
    return cx.addElement(cx.elt("SeratBlockRef", pos, cx.offset + idEndLocal));
  },
};

/**
 * The brackets of a bracketed field `[key:: value]` inside a link's brackets (#366; ADR-0021 Amendment 1 §2):
 * `[a [k:: v] b](url)` is one link, where the inner brackets would otherwise take the outer one's place.
 * The closers of a section are found in one pass.
 */
interface FieldBrackets {
  /** Each `[` of the section and its `]`. */
  openers: Map<number, number>;
  /** The `[` that stand inside a link's brackets. */
  inLink: Set<number>;
  /** The `]` of the fields taken. */
  closers: Set<number>;
}

const fieldClosers = new WeakMap<InlineContext, FieldBrackets>();

function bracketsOf(cx: InlineContext): FieldBrackets {
  let found = fieldClosers.get(cx);
  if (!found) {
    found = { openers: new Map(), inLink: new Set(), closers: new Set() };
    const open: number[] = [];
    const text = cx.text;
    for (let at = 0; at < text.length; at += 1) {
      const c = text[at];
      if (c === "\\") at += 1;
      else if (c === "\n") open.length = 0;
      else if (c === "[") open.push(at);
      else if (c === "]" && open.length) found.openers.set(open.pop()!, at);
    }
    let linked = -1; // the furthest `]` of a link opened so far
    for (const [from, to] of [...found.openers].sort((a, b) => a[0] - b[0])) {
      if (from < linked) found.inLink.add(from);
      if (text[to + 1] === "(") linked = Math.max(linked, to);
    }
    fieldClosers.set(cx, found);
  }
  return found;
}

const fieldBracket: InlineParser = {
  name: "SeratFieldBracket",
  before: "Link",
  parse(cx: InlineContext, next: number, pos: number): number {
    if (next === CH_RBRACKET) {
      return fieldClosers.get(cx)?.closers.has(pos) ? cx.addElement(cx.elt("SeratFieldBracket", pos, pos + 1)) : -1;
    }
    if (next !== CH_LBRACKET) return -1;
    const at = pos - cx.offset;
    if (!FIELD_OPEN.test(cx.text.slice(at, at + 200))) return -1;
    const { openers, inLink, closers } = bracketsOf(cx);
    const close = openers.get(at);
    // Anywhere else the parser's own `Link` stands, and is one only if the note defines its label (`isLink`).
    if (close === undefined || !inLink.has(at) || cx.text[close + 1] === "(") return -1;
    closers.add(cx.offset + close);
    return cx.addElement(cx.elt("SeratFieldBracket", pos, pos + 1));
  },
};

/** `[^label]` footnote references. Footnote *definitions* (`[^label]:
 * text`, block-level, always at column 0) are left as plain paragraph text
 * for P1 — they still round-trip byte-for-byte (C-01), they are simply not
 * specially decorated yet; the reference form is the one that appears
 * inline in running prose and is what the reveal rule most needs to hide. */
const footnoteRef: InlineParser = {
  name: "SeratFootnoteRef",
  before: "Link",
  parse(cx: InlineContext, next: number, pos: number): number {
    if (next !== CH_LBRACKET || cx.char(pos + 1) !== CH_CARET) {
      return -1;
    }
    const localStart = pos - cx.offset;
    const rest = cx.text.slice(localStart + 2);
    const match = /^[^\s[\]]+\]/.exec(rest);
    if (!match) {
      return -1;
    }
    const end = cx.offset + localStart + 2 + match[0].length;
    return cx.addElement(cx.elt("SeratFootnoteRef", pos, end));
  },
};

/** Highlight tags for the Serat nodes, so `typography.ts`'s `HighlightStyle` can style them. The link-like
 * ones are sub-tags of `tags.link`: a style written for plain links applies to them too, and a more
 * specific rule can still tell them apart. `blockRef` and `field` are plain tags with no parent (they
 * are always-visible machine syntax, components.md section 3), so no generic style leaks onto them. */
export const seratTags = {
  wikiLink: Tag.define("wikiLink", tags.link),
  embed: Tag.define("embed", tags.link),
  highlight: Tag.define("highlight"),
  blockRef: Tag.define("blockRef"),
  footnoteRef: Tag.define("footnoteRef", tags.link),
  /** An address that is itself the link: bare, or in `<..>` (#440). */
  bareUrl: Tag.define("bareUrl", tags.url),
};

/** The one `MarkdownExtension` this module exports — pass it to
 * `markdown({ extensions: [gfmAndSeratInline] })` alongside `@lezer/markdown`'s
 * `GFM` bundle. */
export const seratInlineSyntax: MarkdownConfig = {
  defineNodes: [
    { name: "SeratWikiLink", style: seratTags.wikiLink },
    { name: "SeratEmbed", style: seratTags.embed },
    { name: "SeratHighlight", style: seratTags.highlight },
    { name: "SeratBlockRef", style: seratTags.blockRef },
    { name: "SeratFieldBracket" },
    { name: "SeratFootnoteRef", style: seratTags.footnoteRef },
  ],
  props: [styleTags({ "Link/URL Image/URL LinkReference/URL": tags.url, "*/URL": seratTags.bareUrl, "*/Autolink": seratTags.bareUrl })],
  parseInline: [depthGuard, wikiLinkAndEmbed, highlight, blockRef, fieldBracket, footnoteRef],
};

/** Node type names this module adds — used by `reveal.ts` to know which
 * nodes to look at, and by `reveal.ts`/`preview.ts` to know which of them
 * are exempt from the hide rule (block refs and inline fields). */
export const SERAT_REVEALABLE_NODE_TYPES = new Set([
  "SeratWikiLink",
  "SeratEmbed",
  "SeratHighlight",
  "SeratFootnoteRef",
]);

/** components.md §3: never hidden by the reveal rule. */
export const SERAT_ALWAYS_VISIBLE_NODE_TYPES = new Set(["SeratBlockRef"]);
