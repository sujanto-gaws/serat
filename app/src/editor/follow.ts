// Following a link by mouse and keyboard (tasks #439, #440; FR-EDT-02, FR-EDT-03, FR-NAV-04, NFR-USE-01,
// NFR-SEC-01; US-02, US-03; editor.md, "Following a link"). The rule: what is drawn as a link opens on a
// click; raw text is text, and takes `⌘` / `Ctrl`+click.
//
// This module decides what a gesture means and where the link is. It resolves nothing and opens nothing: that
// is the `FollowHost`'s. Nothing here runs on the input path (NFR-PRF-02): every handler is a pointer, focus or
// modifier-key event, and the one state field returns at once while no arrival mark stands.

import { Facet, StateEffect, StateField, type Extension } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin, type DecorationSet } from "@codemirror/view";
import { syntaxTree } from "@codemirror/language";
import type { EditorState } from "@codemirror/state";
import type { SyntaxNode } from "@lezer/common";

import { addressTooltip, readAddress } from "@/editor/address";

import { destinationNode } from "@/editor/linkDestination";
import { linkNodeAt } from "@/editor/links";
import { linkKey, parseLinkInner } from "@/editor/linkState";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { selectedLineNumbers } from "@/editor/reveal";
import { escapeUntrusted } from "@/refused/refusedText";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";

/** A link as written: `target` is the text of `[[..]]` before the `|`; `address` is the destination of a
 * Markdown link, or a bare or `<..>` address, read by `readAddress`. */
export type LinkRef = { kind: "wiki"; target: string; isEmbed: boolean } | { kind: "url"; address: string };

/** What the editor's component does for the links of its note. */
export interface FollowHost {
  mac: boolean;
  getPath(): string | null;
  resolve(from: string, targets: string[]): Promise<LinkResolution[]>;
  /** Follows `ref`, written in the open note. `onNothing` runs when there turns out to be no such note. */
  follow(ref: LinkRef, onNothing?: () => void): void;
  /** A web link in a widget or the preview has the keyboard: its address is shown; null when it loses it. */
  focused(href: string | null): void;
}

export const followHost = Facet.define<FollowHost, FollowHost | null>({ combine: (values) => values[0] ?? null });

// ---------------------------------------------------------------------------
// Gestures
// ---------------------------------------------------------------------------

/** A press that moves further than this is a drag: it selects and opens nothing. */
const DRAG_PX = 4;

export const modHeld = (event: MouseEvent | KeyboardEvent, mac: boolean): boolean => (mac ? event.metaKey : event.ctrlKey);

const moved = (from: MouseEvent, to: MouseEvent): boolean =>
  Math.hypot(to.clientX - from.clientX, to.clientY - from.clientY) > DRAG_PX;

/** The document position under the pointer, or `fallback` where the view cannot say. */
function posUnder(view: EditorView, event: MouseEvent, fallback: number): number {
  try {
    return view.posAtCoords({ x: event.clientX, y: event.clientY }, false) ?? fallback;
  } catch {
    return fallback;
  }
}

/**
 * A primary press on a link that may open: nothing moves yet. Moved more than `DRAG_PX` it becomes a
 * selection from the press point, followed until the button comes up; released where it was, `release` runs.
 */
export function press(view: EditorView, down: MouseEvent, anchor: number, release: ((up: MouseEvent) => void) | null): void {
  const root = down.view ?? window;
  let dragged = false;
  let from = anchor;
  const move = (event: MouseEvent): void => {
    if ((event.buttons & 1) === 0) return stop();
    if (!dragged && !moved(down, event)) return;
    if (!dragged) {
      dragged = true;
      from = posUnder(view, down, anchor);
      view.focus();
    }
    view.dispatch({ selection: { anchor: from, head: posUnder(view, event, from) }, scrollIntoView: true, userEvent: "select.pointer" });
  };
  const up = (event: MouseEvent): void => {
    if (event.button !== 0) return;
    stop();
    if (!dragged && !moved(down, event)) release?.(event);
  };
  const stop = (): void => {
    root.removeEventListener("mousemove", move, true);
    root.removeEventListener("mouseup", up, true);
  };
  root.addEventListener("mousemove", move, true);
  root.addEventListener("mouseup", up, true);
}

/** Set by a click that followed a link: the second press of a double click then does nothing, in whatever
 * has opened under the pointer. */
let followedByClick = false;

export function clickFollowed(): void {
  followedByClick = true;
}

function swallowSecondClick(event: MouseEvent): void {
  if (event.detail > 1 && followedByClick) {
    event.preventDefault();
    event.stopImmediatePropagation();
    return;
  }
  followedByClick = false;
}

/** Installed once per editor; returns its removal. */
export function installDoubleClickGuard(): () => void {
  window.addEventListener("mousedown", swallowSecondClick, true);
  return () => window.removeEventListener("mousedown", swallowSecondClick, true);
}

// ---------------------------------------------------------------------------
// Links in the editor's text
// ---------------------------------------------------------------------------

interface TextLink {
  from: number;
  to: number;
  ref: LinkRef;
}

/** The destination written in a `URL` node: without backslash escapes, `&amp;` read. */
const destination = (text: string): string => text.replace(/\\([!-/:-@[-`{-~])/g, "$1").replace(/&amp;/g, "&");

/** The Markdown link or address a node is, or is in. An image is none. */
function urlLink(state: EditorState, start: SyntaxNode): TextLink | null {
  for (let node: SyntaxNode | null = start; node; node = node.parent) {
    const { name } = node;
    if (name === "Image") return null;
    // A link's destination is that link's: go up to it. So is an address in its label, where it has one.
    const parent = node.parent;
    const bare =
      name === "URL" &&
      parent?.name !== "Image" &&
      parent?.name !== "Autolink" &&
      !(parent?.name === "Link" && destinationNode(parent));
    if (name !== "Link" && name !== "Autolink" && !bare) continue;
    const url = bare ? node : destinationNode(node);
    if (!url) return null; // `[text]` alone, or a reference: not followed
    return { from: node.from, to: node.to, ref: { kind: "url", address: destination(state.sliceDoc(url.from, url.to)) } };
  }
  return null;
}

/** The link at `pos`, inside it or beside it. */
export function linkAt(state: EditorState, pos: number): TextLink | null {
  const wiki = linkNodeAt(state, pos);
  if (wiki) return { from: wiki.from, to: wiki.to, ref: { kind: "wiki", target: wiki.link.target, isEmbed: wiki.isEmbed } };
  const tree = syntaxTree(state);
  return urlLink(state, tree.resolveInner(pos, 1)) ?? urlLink(state, tree.resolveInner(pos, -1));
}

const LINK_CLASSES = ".serat-wikilink, .serat-link-resolved, .serat-link-unresolved, .serat-md-link, .serat-url, .serat-marker";

/** The link the pointer is on, read from what is highlighted as one: past a line's end is no link. */
function linkUnder(view: EditorView, target: EventTarget | null): (TextLink & { element: Element }) | null {
  const element = target instanceof Element ? target.closest(LINK_CLASSES) : null;
  if (!element || !view.contentDOM.contains(element)) return null;
  const link = linkAt(view.state, view.posAtDOM(element));
  return link && { element, ...link };
}

/** Drawn: its markers are hidden (live preview, on a line the selection does not touch). */
function drawn(view: EditorView, from: number): boolean {
  if (!view.dom.classList.contains("serat-live")) return false;
  const selected = selectedLineNumbers(view.state.doc, view.state.selection.ranges);
  return !selected.has(view.state.doc.lineAt(from).number);
}

/** The mouse on the editor's own text. `Shift`, `Alt`, the middle and right buttons keep their meanings. */
function onMouseDown(event: MouseEvent, view: EditorView): boolean {
  const host = view.state.facet(followHost);
  if (!host || event.button !== 0 || event.shiftKey || event.altKey || event.detail > 1) return false;
  // A composition would run on into the note that opens: the press is left to end it, and follows nothing.
  if (view.compositionStarted) return false;
  const link = linkUnder(view, event.target);
  if (!link) return false;
  if (!modHeld(event, host.mac)) {
    if (!drawn(view, link.from)) return false;
    // A Markdown link to a note is not followed yet (#437): the click stays the editor's, and this is said.
    if (link.ref.kind === "url" && readAddress(link.ref.address).kind === "path") {
      host.follow(link.ref);
      return false;
    }
  }
  const under = posUnder(view, event, -1);
  const at = under >= link.from && under <= link.to ? under : view.posAtDOM(link.element);
  const doc = view.state.doc;
  press(view, event, at, (up) => {
    // A listener on the window is told the shadow host; the path keeps the element itself.
    if (linkUnder(view, up.composedPath()[0] ?? null)?.from !== link.from) return;
    clickFollowed();
    // A link to nothing is not opened: the caret lands in it, which reveals it for correction.
    host.follow(link.ref, () => {
      if (view.state.doc !== doc) return;
      view.dispatch({ selection: { anchor: at }, userEvent: "select.pointer" });
      view.focus();
    });
  });
  return true;
}

// ---------------------------------------------------------------------------
// Tooltip and pointer
// ---------------------------------------------------------------------------

/** The words of a wikilink's tooltip (editor.md, the table). All of it is escaped as untrusted text. */
export function wikiTooltip(target: string, answer: LinkResolution | undefined): string | null {
  if (!answer) return null;
  const { note, subpath } = parseLinkInner(target);
  if (answer.path === null) return `No note named \u201C${escapeUntrusted(note || target)}\u201D`;
  const path = escapeUntrusted(answer.path);
  if (subpath === null) return path;
  const named = escapeUntrusted(subpath);
  if (answer.subpath_found === false) {
    return `${path} has no ${subpath.startsWith("^") ? "block" : "heading"} \u201C${named}\u201D`;
  }
  return `${path} \u203A ${named}`;
}

/** The tooltip of `ref` and whether it opens anything. */
export async function describeLink(host: FollowHost, ref: LinkRef): Promise<{ text: string; opens: boolean } | null> {
  if (ref.kind === "url") {
    const address = readAddress(ref.address);
    return address.kind === "web" ? { text: addressTooltip(address.href), opens: true } : null;
  }
  const from = host.getPath();
  if (from === null) return null;
  const [answer] = await host.resolve(from, [ref.target]);
  const text = wikiTooltip(ref.target, answer);
  return text === null ? null : { text, opens: answer!.path !== null };
}

/** Hover: the tooltip and the pointer go on `.cm-editor`, which CodeMirror does not watch for changes. */
const hover = ViewPlugin.fromClass(
  class {
    private over: (TextLink & { element: Element }) | null = null;
    private mod = false;
    private opens = false;
    private seq = 0;

    constructor(private readonly view: EditorView) {
      window.addEventListener("keydown", this.key);
      window.addEventListener("keyup", this.key);
      window.addEventListener("blur", this.forget);
    }

    move(event: MouseEvent): void {
      const host = this.view.state.facet(followHost);
      if (!host) return;
      this.mod = modHeld(event, host.mac);
      const link = linkUnder(this.view, event.target);
      if (link?.element === this.over?.element) return this.show();
      this.clear();
      if (!link) return;
      this.over = link;
      const seq = ++this.seq;
      void describeLink(host, link.ref).then((told) => {
        if (seq !== this.seq || !told) return;
        const hint = told.opens && !drawn(this.view, link.from) ? `\n${host.mac ? "\u2318-click" : "Ctrl+click"} to open` : "";
        this.view.dom.title = told.text + hint;
        this.opens = told.opens;
        this.show();
      });
    }

    private show(): void {
      if (!this.over) return;
      const open = drawn(this.view, this.over.from) || this.mod;
      this.view.dom.setAttribute("data-serat-link", this.opens && open ? "open" : "text");
    }

    clear(): void {
      this.over = null;
      this.opens = false;
      this.seq += 1;
      this.view.dom.removeAttribute("title");
      this.view.dom.removeAttribute("data-serat-link");
    }

    private key = (event: KeyboardEvent): void => {
      if (!this.over || (event.key !== "Control" && event.key !== "Meta")) return;
      const host = this.view.state.facet(followHost);
      this.mod = !!host && modHeld(event, host.mac);
      this.show();
    };

    private forget = (): void => {
      this.mod = false;
      this.show();
    };

    destroy(): void {
      window.removeEventListener("keydown", this.key);
      window.removeEventListener("keyup", this.key);
      window.removeEventListener("blur", this.forget);
    }
  },
  {
    eventHandlers: {
      mouseover(event) {
        this.move(event);
      },
      mousemove(event) {
        this.move(event);
      },
      mouseleave() {
        this.clear();
      },
    },
  },
);

// ---------------------------------------------------------------------------
// The arrival mark
// ---------------------------------------------------------------------------

/** How long the target of a followed link stays marked. */
export const ARRIVAL_MS = 1500;

/** The lines of `[from, to]`, or null to take the mark down. */
export const setArrival = StateEffect.define<{ from: number; to: number } | null>();

const arrivalLine = Decoration.line({ class: "serat-arrival" });

const arrivalField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, tr) {
    for (const effect of tr.effects) {
      if (!effect.is(setArrival)) continue;
      if (effect.value === null) return Decoration.none;
      const { doc } = tr.state;
      const lines = [];
      for (let n = doc.lineAt(effect.value.from).number, end = doc.lineAt(effect.value.to).number; n <= end; n++) {
        lines.push(arrivalLine.range(doc.line(n).from));
      }
      return Decoration.set(lines);
    }
    // Typing or a click removes it at once.
    if (value !== Decoration.none && (tr.docChanged || tr.isUserEvent("select.pointer"))) return Decoration.none;
    return value;
  },
  provide: (field) => EditorView.decorations.from(field),
});

const arrivalTimer = ViewPlugin.fromClass(
  class {
    private timer: ReturnType<typeof setTimeout> | null = null;
    constructor(private readonly view: EditorView) {}
    update(update: import("@codemirror/view").ViewUpdate): void {
      for (const tr of update.transactions) {
        if (!tr.effects.some((e) => e.is(setArrival) && e.value !== null)) continue;
        if (this.timer) clearTimeout(this.timer);
        this.timer = setTimeout(() => this.view.dispatch({ effects: setArrival.of(null) }), ARRIVAL_MS);
      }
    }
    destroy(): void {
      if (this.timer) clearTimeout(this.timer);
    }
  },
);

// ---------------------------------------------------------------------------
// Links drawn inside widgets (table cells, callouts)
// ---------------------------------------------------------------------------

const parser = seratMarkdown().language.parser;

interface WrittenLink {
  from: number;
  to: number;
  ref: LinkRef;
  label: string;
}

/** The links of a widget's text, which is shown without any other inline rendering. A Markdown link to a
 * note stays as written (#437). */
export function linksIn(text: string): WrittenLink[] {
  if (!/\[\[|\]\(|<|:\/\/|www\.|@/.test(text)) return [];
  const found: WrittenLink[] = [];
  parser.parse(text).iterate({
    enter(node) {
      const { name, from, to } = node;
      if (name === "SeratWikiLink") {
        const parsed = parseLinkInner(text.slice(from + 2, to - 2));
        const ref: LinkRef = { kind: "wiki", target: parsed.target, isEmbed: false };
        found.push({ from, to, ref, label: parsed.display ?? parsed.target });
        return false;
      }
      if (name === "Image") return false;
      if (name !== "Link" && name !== "Autolink" && name !== "URL") return true;
      // Without a destination, `[..]` is text, and an address in it is one of its own.
      const url = name === "URL" ? node.node : destinationNode(node.node);
      if (!url) return true;
      const address = destination(text.slice(url.from, url.to));
      if (readAddress(address).kind === "path") return false;
      const marks = node.node.getChildren("LinkMark");
      const label = name === "Link" && marks.length > 1 ? text.slice(marks[0].to, marks[1].from) : text.slice(url.from, url.to);
      found.push({ from, to, ref: { kind: "url", address }, label });
      return false;
    },
  });
  return found;
}

/**
 * Appends `text` to `parent` with its links drawn as links. `root` is the widget, whose place in the note is
 * asked at the moment of a gesture (a widget outlives edits above it).
 */
export function appendLinked(parent: Node, text: string, view: EditorView | undefined, root: HTMLElement): void {
  const host = view?.state.facet(followHost);
  const links = host ? linksIn(text) : [];
  if (!view || !host || links.length === 0) {
    parent.appendChild(document.createTextNode(text));
    return;
  }
  let at = 0;
  for (const link of links) {
    if (link.from > at) parent.appendChild(document.createTextNode(text.slice(at, link.from)));
    parent.appendChild(widgetLink(view, host, root, link.ref, link.label, text.slice(link.from, link.to)));
    at = link.to;
  }
  if (at < text.length) parent.appendChild(document.createTextNode(text.slice(at)));
}

type Told = (answer: LinkResolution | undefined) => void;
let batch: { host: FollowHost; from: string; waiting: Array<[string, Told]> } | null = null;

/** One `resolve_links` call for all the links that the widgets of one draw hold. */
function resolveSoon(host: FollowHost, from: string, target: string, told: Told): void {
  if (batch?.host !== host || batch.from !== from) {
    const mine = (batch = { host, from, waiting: [] as Array<[string, Told]> });
    queueMicrotask(() => {
      if (batch === mine) batch = null;
      void host.resolve(from, mine.waiting.map(([wanted]) => wanted)).then((answers) => {
        const found = new Map(answers.map((answer) => [linkKey(answer.target), answer]));
        for (const [wanted, done] of mine.waiting) done(found.get(linkKey(wanted)));
      });
    });
  }
  batch.waiting.push([target, told]);
}

/** Focus that came by the keyboard, not by a click. */
export function keyboardFocus(element: Element): boolean {
  try {
    return element.matches(":focus-visible");
  } catch {
    return true;
  }
}

function widgetLink(view: EditorView, host: FollowHost, root: HTMLElement, ref: LinkRef, label: string, raw: string): HTMLElement {
  const a = document.createElement("a");
  a.className = "serat-widget-link";
  a.href = "#";
  a.draggable = false;
  a.textContent = label;
  /** Where the link is written: its first occurrence from the widget's start. */
  const source = (): number => {
    const start = view.posAtDOM(root);
    const at = view.state.sliceDoc(start, Math.min(view.state.doc.length, start + 20_000)).indexOf(raw);
    return start + Math.max(at, 0);
  };
  let down: MouseEvent | null = null;
  let composing = false;
  a.addEventListener("mousedown", (event) => {
    down = event;
    composing = view.compositionStarted; // as in `onMouseDown`
    if (composing) return;
    if (event.button !== 0 || event.shiftKey || event.altKey) return; // theirs: see `ignoresLink`
    event.preventDefault();
    press(view, event, source(), null);
  });
  a.addEventListener("click", (event) => {
    event.preventDefault(); // never a navigation, and never the opener plugin's own handling of it
    const from = down;
    down = null;
    if (event.button !== 0 || event.shiftKey || event.altKey || event.detail > 1) return;
    if (event.detail > 0 && composing) return;
    if (event.detail > 0 && from && moved(from, event)) return;
    if (event.detail > 0) clickFollowed();
    const doc = view.state.doc;
    host.follow(ref, () => {
      if (view.state.doc !== doc) return;
      view.dispatch({ selection: { anchor: source() + 2 }, userEvent: "select.pointer" });
      view.focus();
    });
  });
  a.addEventListener("auxclick", (event) => event.preventDefault());
  a.addEventListener("keydown", (event) => {
    if (event.repeat && event.key === "Enter") event.preventDefault(); // held down, one follow
  });
  const describe = (): void => {
    void describeLink(host, ref).then((told) => {
      if (told) a.title = told.text;
    });
  };
  if (ref.kind === "url") {
    // Set now, so that it is the link's description before it is pointed at.
    const address = readAddress(ref.address);
    if (address.kind === "web") {
      // A widget is built inside the view's update: a hint that fails costs the hint, never the view.
      try {
        a.title = addressTooltip(address.href);
      } catch {
        /* no title */
      }
      a.addEventListener("focus", () => {
        if (keyboardFocus(a)) host.focused(address.href);
      });
      a.addEventListener("blur", () => host.focused(null));
    }
    return a;
  }
  a.addEventListener("mouseenter", describe);
  a.addEventListener("focus", describe);
  // At rest: a link to nothing, or to a heading that is not there, never looks sound.
  const from = host.getPath();
  if (from !== null) {
    resolveSoon(host, from, ref.target, (answer) => {
      // The link's description from the start, so that a link to nothing says so before it is pointed at.
      const told = wikiTooltip(ref.target, answer);
      if (told !== null) a.title = told;
      a.classList.toggle("serat-widget-missing", answer?.path === null);
      a.classList.toggle("serat-widget-missing-part", !!answer?.path && answer.subpath_found === false);
    });
  }
  return a;
}

/** For a widget's `ignoreEvent`: the events of its links are theirs, except those that keep an editor meaning. */
export function ignoresLink(event: Event): boolean {
  const target = event.target instanceof Element ? event.target.closest("a.serat-widget-link") : null;
  if (!target) return false;
  if (event instanceof MouseEvent) return !event.shiftKey && !event.altKey;
  return true;
}

const followTheme = EditorView.baseTheme({
  '&[data-serat-link="open"] .cm-content, &[data-serat-link="open"] .cm-content *': { cursor: "pointer" },
  '&[data-serat-link="open"] .serat-link-resolved:hover, &[data-serat-link="open"] .serat-link-resolved:hover *': {
    textDecorationColor: "currentColor",
  },
  // A bare or `<..>` address is a link wherever it stands (not the `(url)` half of `[text](url)`).
  "&.serat-live .serat-url.serat-bare-link": {
    fontFamily: "inherit",
    fontSize: "inherit",
    color: "var(--serat-text-link)",
    textDecoration: "underline",
    textDecorationThickness: "1px",
    textUnderlineOffset: "0.2em",
  },
  ".serat-arrival": {
    background: "var(--serat-surface-selected)",
    boxShadow: "inset 2px 0 0 var(--serat-accent-interactive)",
  },
  ".serat-widget-link": {
    color: "var(--serat-text-link)",
    textDecoration: "underline",
    textDecorationThickness: "1px",
    textUnderlineOffset: "0.2em",
    cursor: "pointer",
  },
  ".serat-widget-link.serat-widget-missing": {
    color: "var(--serat-unresolved-link)",
    textDecorationStyle: "dotted",
    cursor: "text",
  },
  ".serat-widget-link.serat-widget-missing-part": {
    textDecorationStyle: "dashed",
    textDecorationColor: "var(--serat-accent-secondary)",
  },
});

export function followExtensions(host: FollowHost): Extension[] {
  return [followHost.of(host), EditorView.domEventHandlers({ mousedown: onMouseDown }), hover, arrivalField, arrivalTimer, followTheme];
}
