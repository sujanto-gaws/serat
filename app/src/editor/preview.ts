// The preview renderer (architecture.md §9.3): "Split preview and embeds
// share one renderer: markdown-it with GFM, footnote and wikilink plugins,
// plus the resolver above. ... Rendered HTML passes a strict allowlist
// sanitiser before it reaches the DOM" (`sanitize.ts`).
//
// `markdown-it` is dynamically imported — NFR-PRF-01's "don't bloat the
// startup bundle" — so a session that never opens split preview or an embed
// never pays for it. GFM's table/task-list/strikethrough extensions ship
// with `markdown-it`'s own defaults plus `html: false` (never trust raw
// HTML from the note without sanitising it regardless, but disabling it in
// the parser first is one fewer thing the sanitiser has to catch) and
// `linkify: true` (bare URLs, GFM autolinks).
//
// Wikilink resolution (§9.3: "the editor resolves through one batched
// command per viewport change... before the index is Ready, links resolve
// by file name against the ADR-0015 tree listings") is task #22's IPC
// surface; this renderer draws every `[[target]]` as an unresolved-styled
// span for now so the preview never blocks on it landing, and is the one
// obvious place #22 plugs a resolver in (`WikiLinkResolver` below).

import type { MarkdownIt, StateBlock, StateInline, Token } from "markdown-it";

import { isImageTarget } from "@/editor/assetUrl";
import { closeOfLink, readLink } from "@/editor/linkText";
import { sanitizeToFragment } from "@/editor/sanitize";

export interface WikiLinkResolver {
  /** Returns the resolved vault-relative path, or `null` if unresolved —
   * task #22's batched resolution. Absent (the P1-default renderer) means
   * every wikilink renders unresolved, which is a legible, honest state
   * (§9.3's "Link unresolved" row), never a broken one. */
  resolve(target: string): string | null;
}

/** `md.render`'s `env`: carries this render's marker nonce to the rules. */
interface RenderEnv {
  nonce?: string;
  [key: string]: unknown;
}

function markerPrefix(env?: RenderEnv): string {
  return `serat-${env?.nonce ?? ""}:`;
}

function newNonce(): string {
  const bytes = new Uint8Array(12);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

let markdownItPromise: Promise<MarkdownIt> | null = null;

async function getMarkdownIt(): Promise<MarkdownIt> {
  if (!markdownItPromise) {
    markdownItPromise = import("markdown-it").then(({ default: MarkdownItCtor }) => {
      const md = new MarkdownItCtor({
        html: false,
        linkify: true,
        breaks: false,
      });
      md.use(wikiLinkPlugin);
      md.use(picturePlugin);
      md.use(taskListPlugin);
      md.use(footnoteRefPlugin);
      md.use(footnoteSectionPlugin);
      md.use(calloutPlugin);
      return md;
    });
  }
  return markdownItPromise;
}

/** A minimal `markdown-it` inline rule for `[[target]]` / `[[target|text]]`
 * / `![[target]]`, ahead of task #22's real resolver landing. Renders an
 * `<a data-wikilink="…">` (resolved styling/interaction is `Preview.vue`'s
 * job) or, for an embed, a `<span data-embed-placeholder="…">` holding its
 * name, which `Preview.vue` fills with the image or a link (#452).
 */
function wikiLinkPlugin(md: MarkdownIt): void {
  md.inline.ruler.before("link", "serat_wikilink", (state: StateInline, silent: boolean) => {
    const src = state.src;
    const start = state.pos;
    const isEmbed = src[start] === "!" && src[start + 1] === "[" && src[start + 2] === "[";
    const bracketStart = isEmbed ? start + 1 : start;
    if (src[bracketStart] !== "[" || src[bracketStart + 1] !== "[") {
      return false;
    }
    const close = closeOfLink(src, bracketStart + 2);
    if (close < 0) {
      return false;
    }
    const inner = src.slice(bracketStart + 2, close);
    if (!inner) {
      return false;
    }
    // markdown-it asks silently when it skips over a link's label or a footnote: the position must move then too,
    // or it throws and nothing of the note is drawn.
    if (silent) {
      state.pos = close + 2;
      return true;
    }
    const { target, display: given } = readLink(inner);
    const display = given ?? target;

    const token = state.push(isEmbed ? "serat_embed" : "serat_wikilink", "", 0);
    token.meta = { target, display };
    state.pos = close + 2;
    return true;
  });

  md.renderer.rules.serat_wikilink = (tokens: Token[], idx: number, _o: unknown, env?: RenderEnv) => {
    const { target, display } = tokens[idx].meta as { target: string; display: string };
    const escapedDisplay = md.utils.escapeHtml(display);
    // Unresolved by default (see the module note above); `data-target`
    // carries the raw target text so a future resolver pass, or the
    // click handler, can look it up without re-parsing markup.
    // The marker is requested via a nonce-prefixed href, which the
    // sanitiser rewrites into `data-wikilink` after sanitising.
    return `<a href="#${markerPrefix(env)}wikilink:${encodeURIComponent(target)}">${escapedDisplay}</a>`;
  };

  md.renderer.rules.serat_embed = (tokens: Token[], idx: number, _o: unknown, env?: RenderEnv) => {
    const { target, display } = tokens[idx].meta as { target: string; display: string };
    // Not an <img> here: the file is found, and asked about, by the pane that shows it. A number after the
    // bar is an image's width; after anything else it is a name.
    const width = isImageTarget(target) && /^\d+$/.test(display) ? `:${display}` : "";
    return `<span title="${markerPrefix(env)}embed:${encodeURIComponent(target)}${width}">${md.utils.escapeHtml(width ? target : display)}</span>`;
  };
}

/** What an image's label says, without markers: its alt text. */
function altOf(tokens: Token[]): string {
  let out = "";
  for (const token of tokens) {
    if (token.type === "softbreak" || token.type === "hardbreak") out += " ";
    else if (token.type === "serat_wikilink") out += (token.meta as { display: string }).display;
    else if (token.children) out += altOf(token.children);
    else out += token.content;
  }
  return out;
}

/** More of an address than this is neither looked up nor shown. */
const ADDRESS_KEPT = 4200;

/** Where a picture goes: not an `<img>`, but its alt text with its address, which the pane that shows it draws,
 * marks and looks up (#459). */
function pictureMarker(md: MarkdownIt, env: RenderEnv | undefined, address: string, alt: string): string {
  const kept = address.slice(0, ADDRESS_KEPT).replace(/\p{Surrogate}/gu, "\uFFFD");
  return `<span title="${markerPrefix(env)}picture:${encodeURIComponent(kept)}">${md.utils.escapeHtml(alt)}</span>`;
}

/**
 * `![alt](address)` (#459; FR-EDT-10, NFR-SEC-01), read with markdown-it's own helpers ahead of its `image` rule,
 * which gives the address encoded and takes `![a](file:///x.png)` and most `data:` for plain text, so that they
 * would get no mark. `validateLink` stays as it is for links. A reference (`![a][r]`) is still the `image` rule's;
 * only what it draws changes.
 */
function picturePlugin(md: MarkdownIt): void {
  md.inline.ruler.before("image", "serat_picture", (state: StateInline, silent: boolean) => {
    const { src, posMax: max } = state;
    const start = state.pos;
    if (src[start] !== "!" || src[start + 1] !== "[") return false;
    const labelEnd = md.helpers.parseLinkLabel(state, start + 1, false);
    if (labelEnd < 0 || src[labelEnd + 1] !== "(") return false;
    const skip = (at: number): number => {
      while (at < max && (src[at] === " " || src[at] === "\n")) at++;
      return at;
    };
    let pos = skip(labelEnd + 2);
    let address = "";
    const destination = md.helpers.parseLinkDestination(src, pos, max);
    if (destination.ok) {
      address = destination.str;
      pos = destination.pos;
    }
    const spaced = pos;
    pos = skip(pos);
    const title = md.helpers.parseLinkTitle(src, pos, max);
    if (pos < max && spaced !== pos && title.ok) pos = skip(title.pos);
    if (pos >= max || src[pos] !== ")") return false;
    if (!silent) {
      const children: Token[] = [];
      md.inline.parse(src.slice(start + 2, labelEnd), md, state.env, children);
      const token = state.push("serat_picture", "", 0);
      token.meta = { address, alt: altOf(children) };
    }
    state.pos = pos + 1;
    return true;
  });

  md.renderer.rules.serat_picture = (tokens: Token[], idx: number, _o: unknown, env?: RenderEnv) => {
    const { address, alt } = tokens[idx].meta as { address: string; alt: string };
    return pictureMarker(md, env, address, alt);
  };
  md.renderer.rules.image = (tokens: Token[], idx: number, _o: unknown, env?: RenderEnv) => {
    const token = tokens[idx];
    // Read back for the mark, so that it shows what the note says and not the encoding.
    const address = md.normalizeLinkText(String(token.attrGet("src") ?? ""));
    return pictureMarker(md, env, address, altOf(token.children ?? []));
  };
}

/** GFM task lists (`- [ ] x`, `- [x] y`): markdown-it has no native concept
 * of these — this rewrites a list item's leading `[ ]`/`[x]` inline token
 * into a (disabled, read-only — this is a render, not a form) checkbox,
 * post-parse, the same technique `markdown-it-task-lists` uses. */
function taskListPlugin(md: MarkdownIt): void {
  md.core.ruler.push("serat_task_list", (state: import("markdown-it").StateCore) => {
    const { tokens } = state;
    for (let i = 0; i < tokens.length; i++) {
      if (tokens[i].type !== "list_item_open") continue;
      const inline = tokens[i + 2];
      if (!inline || inline.type !== "inline" || !inline.children || inline.children.length === 0) continue;
      const first = inline.children[0];
      if (first.type !== "text") continue;
      const match = /^\[( |x|X)\]\s+/.exec(first.content);
      if (!match) continue;
      const checked = match[1].toLowerCase() === "x";
      first.content = first.content.slice(match[0].length);
      const checkbox = new state.Token("html_inline", "", 0);
      checkbox.content = `<input type="checkbox" disabled${checked ? " checked" : ""}> `;
      inline.children.unshift(checkbox);
      tokens[i].attrJoin("class", "serat-task-list-item");
    }
    return true;
  });
}

/** `[^label]` footnote references (architecture.md §9.3's custom-inline
 * list). Renders a superscript anchor; the definition line
 * (`[^label]: text`) is left as ordinary paragraph text in P1's preview —
 * source-accurate (C-01: nothing is rewritten) but not yet collected into a
 * numbered footnotes section, which is a known scope gap for a follow-up
 * task, not a silent omission. */
function footnoteRefPlugin(md: MarkdownIt): void {
  md.inline.ruler.before("link", "serat_footnote_ref", (state: StateInline, silent: boolean) => {
    const src = state.src;
    const start = state.pos;
    if (src[start] !== "[" || src[start + 1] !== "^") {
      return false;
    }
    const close = src.indexOf("]", start + 2);
    if (close < 0) {
      return false;
    }
    const label = src.slice(start + 2, close);
    if (!label || /\s/.test(label)) {
      return false;
    }
    // As for a wikilink above: silent mode must move the position too.
    if (silent) {
      state.pos = close + 1;
      return true;
    }
    const token = state.push("serat_footnote_ref", "", 0);
    token.meta = { label };
    state.pos = close + 1;
    return true;
  });

  md.renderer.rules.serat_footnote_ref = (tokens: Token[], idx: number, _o: unknown, env?: RenderEnv) => {
    const { label } = tokens[idx].meta as { label: string };
    const escaped = md.utils.escapeHtml(label);
    return `<sup><a href="#${markerPrefix(env)}fnref:${encodeURIComponent(label)}">${escaped}</a></sup>`;
  };
}

/** Obsidian callouts: a blockquote whose first line is `[!type] Title`. The
 * blockquote is rewritten to a `<div>` carrying a nonce-prefixed `title`, which
 * the sanitiser turns into `data-callout` after sanitising (an incoming
 * `data-callout` is stripped like every other `data-*`, so a document cannot
 * forge one). The title line becomes a `<strong>`. */
function calloutPlugin(md: MarkdownIt): void {
  md.core.ruler.push("serat_callout", (state: import("markdown-it").StateCore) => {
    const { tokens } = state;
    const nonce = (state.env as RenderEnv | undefined)?.nonce ?? "";
    for (let i = 0; i < tokens.length; i++) {
      if (tokens[i].type !== "blockquote_open") continue;
      const inline = tokens[i + 2];
      if (tokens[i + 1]?.type !== "paragraph_open" || !inline || inline.type !== "inline" || !inline.children?.length) {
        continue;
      }
      const first = inline.children[0];
      const match = /^\[!([\w-]+)\][ \t]*/.exec(first.type === "text" ? first.content : "");
      if (!match) continue;
      const type = match[1].toLowerCase();
      const title = first.content.slice(match[0].length) || type.charAt(0).toUpperCase() + type.slice(1);
      first.content = title;
      inline.children.unshift(new state.Token("strong_open", "strong", 1));
      inline.children.splice(2, 0, new state.Token("strong_close", "strong", -1));
      // Matching close: the next blockquote_close at the same nesting level.
      let depth = 0;
      for (let j = i; j < tokens.length; j++) {
        if (tokens[j].type === "blockquote_open") depth += 1;
        if (tokens[j].type === "blockquote_close") {
          depth -= 1;
          if (depth === 0) {
            tokens[j].tag = "div";
            break;
          }
        }
      }
      tokens[i].tag = "div";
      tokens[i].attrSet("title", `serat-${nonce}:callout:${encodeURIComponent(type)}`);
    }
    return true;
  });
}

type FootnoteDef = { label: string; content: string };

/** `[^label]: text` definitions (single-line): collected out of the flow and
 * rendered as a numbered section after the content, so the preview shows
 * footnotes where Obsidian does instead of leaving them as stray paragraphs.
 * The source is never rewritten (C-01). Chunked rendering renders each chunk
 * separately, so a definition is listed in the chunk that contains it. */
function footnoteSectionPlugin(md: MarkdownIt): void {
  md.block.ruler.before(
    "reference",
    "serat_footnote_def",
    (state: StateBlock, startLine: number, _endLine: number, silent: boolean) => {
      if (state.sCount[startLine] - state.blkIndent >= 4) return false;
      const pos = state.bMarks[startLine] + state.tShift[startLine];
      const line = state.src.slice(pos, state.eMarks[startLine]);
      const match = /^\[\^([^\]\s]+)\]:[ \t]*(.*)$/.exec(line);
      if (!match) return false;
      if (silent) return true;
      const env = state.env as { footnotes?: FootnoteDef[] };
      (env.footnotes ??= []).push({ label: match[1], content: match[2] });
      state.line = startLine + 1;
      return true;
    },
  );
  md.core.ruler.push("serat_footnote_section", (state: import("markdown-it").StateCore) => {
    const defs = (state.env as { footnotes?: FootnoteDef[] }).footnotes;
    if (!defs || defs.length === 0) return true;
    const push = (type: string, tag: string, nesting: 1 | 0 | -1): Token => {
      const token = new state.Token(type, tag, nesting);
      token.block = true;
      state.tokens.push(token);
      return token;
    };
    push("hr", "hr", 0);
    push("ordered_list_open", "ol", 1);
    for (const def of defs) {
      const item = push("list_item_open", "li", 1);
      item.attrSet("title", `serat-${(state.env as RenderEnv).nonce ?? ""}:fnitem:${encodeURIComponent(def.label)}`);
      push("paragraph_open", "p", 1);
      const inline = push("inline", "", 0);
      inline.content = def.content;
      inline.children = [];
      state.md.inline.parse(def.content, state.md, state.env, inline.children);
      push("paragraph_close", "p", -1);
      push("list_item_close", "li", -1);
    }
    push("ordered_list_close", "ol", -1);
    return true;
  });
}

/**
 * Renders `markdownSource` to a sanitised `DocumentFragment`, ready to
 * mount. Chunked rendering for large notes (FR-EDT-10: "a 5,000-line note
 * never renders in one frame") is the caller's job — `renderChunked` below
 * — because chunking needs to interleave with the DOM, which a pure render
 * function should not assume how to do.
 */
export async function renderMarkdownToFragment(markdownSource: string, doc: Document = document): Promise<DocumentFragment> {
  const md = await getMarkdownIt();
  const nonce = newNonce();
  const html = md.render(markdownSource, { nonce } satisfies RenderEnv);
  return sanitizeToFragment(html, doc, { markerNonce: nonce });
}

/**
 * Splits a note into block-level chunks by blank-line-separated groups of
 * lines, for progressive, idle-scheduled rendering (§9.3's split-preview
 * section: "The render is scheduled in idle time and chunked, so a
 * 5,000-line note never renders in one frame"). A pure function — the
 * scheduling itself is `Preview.vue`'s job, using
 * `requestIdleCallback`/`setTimeout` as the environment allows.
 */
export function chunkMarkdownSource(markdownSource: string, targetLinesPerChunk = 200): string[] {
  const lines = markdownSource.split("\n");
  if (lines.length <= targetLinesPerChunk) {
    return [markdownSource];
  }
  const chunks: string[] = [];
  let current: string[] = [];
  for (const line of lines) {
    current.push(line);
    if (current.length >= targetLinesPerChunk && line.trim() === "") {
      chunks.push(current.join("\n"));
      current = [];
    }
  }
  if (current.length > 0) {
    chunks.push(current.join("\n"));
  }
  return chunks;
}
