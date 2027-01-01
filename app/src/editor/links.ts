// Wikilinks in the editor (FR-EDT-03, FR-EDT-04, FR-NAV-03, US-04; ADR-0016,
// ADR-0017; architecture.md §9.3 "Links and embeds").
//
//   - Styling: a debounced viewport scan sends ONE `resolve_links` batch for
//     targets not yet answered; resolved / unresolved links get a mark
//     decoration. Nothing on the keystroke path calls IPC: edits only map the
//     existing decorations, and the scan runs after the user pauses.
//   - Completion: `[[` + two characters queries `switcher_query` (same corpus
//     and ranking as the switcher; the server's order is kept), then `#` and
//     `^` complete a resolved note's headings and block ids via `note_anchors`.
//   - Follow link: `followLinkAt` finds the link under the cursor for the
//     host to navigate; this module never navigates.
//
// C-01/C-04: link text is never rewritten. Completion replaces only the
// fragment the user typed after `[[`; decorations are display-only.

import { autocompletion, closeCompletion, type Completion, type CompletionContext, type CompletionSource } from "@codemirror/autocomplete";
import { ensureSyntaxTree, syntaxTree } from "@codemirror/language";
import { type EditorState, type Extension, RangeSetBuilder } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";

import type { LinkResolver } from "@/editor/linkResolver";
import { escapeUntrusted } from "@/refused/refusedText";
import { canName, pictureAddress } from "@/editor/pictureAddress";
import { inTableOrCallout, readPicture } from "@/editor/pictureNode";
import { choiceActivity, watchChoice } from "@/editor/linkChoice";
import { reachOf, type Reaches } from "@/editor/linkReach";
import { changedLine, listReason, refusalLine } from "@/editor/linkRefusal";
import {
  addressesField,
  hasResolutionEffect,
  innerOfLinkNode,
  linkKey,
  parseLinkInner,
  setAddresses,
  refreshLinks,
  resolutionsField,
  setResolutions,
  type ParsedLink,
} from "@/editor/linkState";
import { headingRefusal, linkName, mayPass, writeLink, type LinkFile, type Refusal } from "@/editor/linkText";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";
import { createSwitcherQuerier } from "@/ipc/switcherQuery";

/** Idle time after the last doc/viewport change before the scan runs. */
export const LINK_SCAN_DEBOUNCE_MS = 200;

export interface LinkExtensionDeps {
  ipc: LinkIpcAdapter;
  resolver: LinkResolver;
  /** Vault-relative path of the open note, or null when none is open. */
  getSourcePath(): string | null;
  /** A line for the status strip: why the chosen entry wrote nothing. */
  say?(message: string): void;
  /** Whether something lies over the note, so that nothing is to be written into it. */
  covered?(): boolean;
}

// ---------------------------------------------------------------------------
// Link nodes
// ---------------------------------------------------------------------------

export interface LinkNode {
  from: number;
  to: number;
  isEmbed: boolean;
  link: ParsedLink;
}

function linkNodesIn(state: EditorState, from: number, to: number): LinkNode[] {
  const found: LinkNode[] = [];
  syntaxTree(state).iterate({
    from,
    to,
    enter: (node) => {
      if (node.name !== "SeratWikiLink" && node.name !== "SeratEmbed") return;
      const inner = innerOfLinkNode(state.sliceDoc(node.from, node.to));
      if (inner !== null) {
        found.push({ from: node.from, to: node.to, isEmbed: node.name === "SeratEmbed", link: parseLinkInner(inner) });
      }
      return false;
    },
  });
  return found;
}

/** The addresses of the pictures in `[from, to]` that are looked up: those of the vault, outside tables and
 * callouts, where they are not drawn (#459). */
function pictureAddressesIn(state: EditorState, from: number, to: number): string[] {
  const found: string[] = [];
  syntaxTree(state).iterate({
    from,
    to,
    enter: (node) => {
      if (node.name !== "Image") return;
      if (inTableOrCallout((f, t) => state.sliceDoc(f, t), node.node)) return false;
      const picture = readPicture((f, t) => state.sliceDoc(f, t), node.node);
      if (picture && pictureAddress(picture.address) === "vault" && canName(picture.address)) found.push(picture.address);
      return false;
    },
  });
  return found;
}

/** The link whose source range contains `pos` (inclusive), for follow-link. */
export function linkNodeAt(state: EditorState, pos: number): LinkNode | null {
  const lineStart = state.doc.lineAt(pos);
  return linkNodesIn(state, lineStart.from, lineStart.to).find((n) => n.from <= pos && pos <= n.to) ?? null;
}

// ---------------------------------------------------------------------------
// Decorations + debounced scan
// ---------------------------------------------------------------------------

function buildDecorations(view: EditorView): DecorationSet {
  const resolutions = view.state.field(resolutionsField);
  const builder = new RangeSetBuilder<Decoration>();
  for (const { from, to } of view.visibleRanges) {
    for (const node of linkNodesIn(view.state, from, to)) {
      // `[[#Heading]]` and `[[^id]]` target the current note: always resolved
      // as far as the note goes; only the subpath can be missing.
      const resolution = resolutions.get(linkKey(node.link.target));
      if (!resolution) continue; // not answered yet: no styling, never a guess
      const resolved = resolution.path !== null;
      const subpathMissing = resolved && resolution.subpath_found === false;
      const classes = [resolved ? "serat-link-resolved" : "serat-link-unresolved"];
      if (subpathMissing) classes.push("serat-link-subpath-missing");
      const attributes: Record<string, string> = { class: classes.join(" ") };
      if (!resolved) attributes.title = `No note named “${escapeUntrusted(node.link.note.trim() || node.link.target)}”`;
      builder.add(node.from, node.to, Decoration.mark({ attributes }));
    }
  }
  return builder.finish();
}

function makeLinksPlugin(deps: LinkExtensionDeps) {
  return ViewPlugin.fromClass(
    class {
      decorations: DecorationSet;
      private timer: ReturnType<typeof setTimeout> | null = null;
      private destroyed = false;

      constructor(private readonly view: EditorView) {
        this.decorations = buildDecorations(view);
        this.schedule();
      }

      update(update: ViewUpdate): void {
        const refreshed =
          update.transactions.some((tr) => hasResolutionEffect(tr.effects) || tr.effects.some((e) => e.is(refreshLinks)));
        if (refreshed || (update.viewportChanged && !update.docChanged)) {
          // Cheap: only the visible ranges, no IPC.
          this.decorations = buildDecorations(update.view);
        } else if (update.docChanged) {
          this.decorations = this.decorations.map(update.changes);
        }
        if (update.docChanged || update.viewportChanged || update.transactions.some((tr) => tr.effects.some((e) => e.is(refreshLinks)))) {
          this.schedule();
        }
      }

      /** Debounced: nothing runs until the user pauses (NFR-PRF-02). */
      private schedule(): void {
        if (this.timer) clearTimeout(this.timer);
        this.timer = setTimeout(() => {
          this.timer = null;
          void this.scan();
        }, LINK_SCAN_DEBOUNCE_MS);
      }

      private async scan(): Promise<void> {
        const source = deps.getSourcePath();
        if (!source || this.destroyed) return;
        const targets: string[] = [];
        const addresses: string[] = [];
        for (const { from, to } of this.view.visibleRanges) {
          for (const node of linkNodesIn(this.view.state, from, to)) targets.push(node.link.target);
          addresses.push(...pictureAddressesIn(this.view.state, from, to));
        }
        if (targets.length === 0 && addresses.length === 0) return;
        const asOf = deps.resolver.asOf;
        const { links, pictures } = await deps.resolver.resolveBoth(source, targets, addresses);
        if (this.destroyed || links.length + pictures.length === 0) return;
        if (deps.getSourcePath() !== source) return; // note switched meanwhile
        // Overtaken: a late answer from the file tree would stand over the index's (#459). Whatever dropped the
        // answers has asked for another scan.
        if (deps.resolver.asOf !== asOf) return;
        const effects = [];
        if (links.length > 0) effects.push(setResolutions.of(links));
        if (pictures.length > 0) effects.push(setAddresses.of(pictures));
        this.view.dispatch({ effects });
      }

      destroy(): void {
        this.destroyed = true;
        if (this.timer) clearTimeout(this.timer);
      }
    },
    { decorations: (plugin) => plugin.decorations },
  );
}

const linkTheme = EditorView.baseTheme({
  ".serat-link-resolved": { color: "var(--serat-text-link)" },
  ".serat-link-unresolved": {
    color: "var(--serat-unresolved-link)",
    textDecoration: "underline dotted",
  },
  ".serat-link-subpath-missing": { textDecoration: "underline dotted" },
  // A refused entry has two lines and says why on the second, upright and never cut (#436).
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li.serat-completion-refused": { whiteSpace: "normal", textOverflow: "clip" },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li.serat-completion-refused:not([aria-selected])": {
    color: "var(--serat-text-secondary)",
  },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li.serat-completion-refused .cm-completionDetail": {
    display: "block",
    margin: "0",
    fontStyle: "normal",
  },
});

// ---------------------------------------------------------------------------
// Completion
// ---------------------------------------------------------------------------

export type LinkCompletionMode =
  | { kind: "name"; query: string; from: number }
  | { kind: "heading"; target: string; query: string; from: number }
  | { kind: "block"; target: string; query: string; from: number };

/**
 * Classifies the text between an open `[[` and the cursor. `inner` is that
 * text (after the brackets), `innerStart` its document offset. Returns null
 * after a `|` (display text is free text) or when a name query is under two
 * characters and completion was not requested explicitly.
 */
export function classifyLinkInput(inner: string, innerStart: number, explicit: boolean): LinkCompletionMode | null {
  if (inner.includes("|")) return null;
  const hash = inner.indexOf("#");
  if (hash >= 0) {
    const target = inner.slice(0, hash);
    const rest = inner.slice(hash + 1);
    if (rest.startsWith("^")) return { kind: "block", target, query: rest.slice(1), from: innerStart + hash + 2 };
    return { kind: "heading", target, query: rest, from: innerStart + hash + 1 };
  }
  const caret = inner.indexOf("^");
  if (caret >= 0) return { kind: "block", target: inner.slice(0, caret), query: inner.slice(caret + 1), from: innerStart + caret + 1 };
  if (inner.length < 2 && !explicit) return null;
  return { kind: "name", query: inner, from: innerStart };
}

/** Replaces `[from, to)` with `text`, adds the closing `]]` only if absent,
 * and leaves the cursor before it so `#`/`^` can follow. */
function insertLinkText(view: EditorView, from: number, to: number, text: string): void {
  const hasClose = view.state.sliceDoc(to, to + 2) === "]]";
  view.dispatch({
    changes: { from, to, insert: hasClose ? text : `${text}]]` },
    selection: { anchor: from + text.length },
    userEvent: "input.complete",
  });
}

/**
 * Writes a heading or a block id after the `#` or `^` that was typed. Spaces before it go, since the index trims
 * them off the name (#415); a `^` with no `#` before it is written `#^`, which every reader takes.
 */
function insertAnchor(view: EditorView, from: number, to: number, text: string): void {
  const before = view.state.sliceDoc(view.state.doc.lineAt(from).from, from);
  const [typed, sign] = /\p{White_Space}*(#\^|#|\^)$/u.exec(before)!;
  insertLinkText(view, from - typed.length, to, `${sign === "^" ? "#^" : sign}${text}`);
}

/** Whether `pos` is in a table's row, where a bar ends the cell. A line that starts with one counts too: a header
 * row typed before its delimiter row is no table yet, and `\\|` is read the same outside a table (#414, #436). */
function inTableRow(state: EditorState, pos: number): boolean {
  if (/^[ \t]*(?:>[ \t]*)*\|/.test(state.doc.lineAt(pos).text)) return true;
  const tree = ensureSyntaxTree(state, pos, 50) ?? syntaxTree(state);
  for (let node: SyntaxNode | null = tree.resolveInner(pos, -1); node; node = node.parent) {
    if (node.name === "Table") return true;
  }
  return false;
}

/** An entry that cannot be written (ui/screens/editor.md, *A link that cannot be written*): it keeps its place,
 * says why, and choosing it closes the list and writes nothing. */
function refusedOption(deps: LinkExtensionDeps, label: string, boost: number, refused: Refusal, name: string): Completion {
  return {
    label,
    detail: `cannot be linked: ${listReason(refused)}`,
    type: REFUSED,
    boost,
    apply: (view) => {
      closeCompletion(view); // no edit closes it
      deps.say?.(refusalLine(refused, name));
    },
  };
}
const REFUSED = "serat-refused";

/**
 * An entry the index did not confirm, for a reason that may pass: choosing it closes the list at once and asks
 * again. It is written only if the person has done nothing meanwhile.
 */
async function askAgain(deps: LinkExtensionDeps, view: EditorView, file: LinkFile, from: number, to: number, alias?: string): Promise<void> {
  closeCompletion(view);
  const source = deps.getSourcePath()!;
  const since = watchChoice(view, () => deps.getSourcePath() !== source || deps.covered?.() === true);
  const [reaches] = await reachOf(deps.resolver, source, [file]);
  const happened = since();
  if (happened === "moved on") return;
  const link = writeLink(file, alias === undefined ? {} : { alias, inTable: inTableRow(view.state, from) }, reaches);
  if ("refused" in link) deps.say?.(refusalLine(link.refused, linkName(file)));
  else if (happened === "outside") deps.say?.(changedLine(linkName(file)));
  else insertLinkText(view, from, to, link.inner);
}

/** Prefix matches first, then substring matches, each in document order; case-insensitive. */
export function rankAnchors(candidates: readonly string[], query: string): string[] {
  const q = query.toLowerCase();
  if (!q) return [...candidates];
  const prefix: string[] = [];
  const inner: string[] = [];
  for (const c of candidates) {
    const lower = c.toLowerCase();
    if (lower.startsWith(q)) prefix.push(c);
    else if (lower.includes(q)) inner.push(c);
  }
  return [...prefix, ...inner];
}

export function makeLinkCompletionSource(deps: LinkExtensionDeps): CompletionSource {
  const querier = createSwitcherQuerier((args) => deps.ipc.switcherQuery(args));
  return async (context: CompletionContext) => {
    const before = context.matchBefore(/\[\[[^[\]\n]*/);
    if (!before) return null;
    const mode = classifyLinkInput(before.text.slice(2), before.from + 2, context.explicit);
    if (!mode) return null;
    // CodeMirror has already superseded this context: no IPC for an answer nobody will read.
    if (context.aborted) return null;
    const source = deps.getSourcePath();

    if (mode.kind === "name") {
      let results;
      try {
        results = await querier.run(mode.query, 50);
      } catch {
        return null; // transport failure: no completions, nothing thrown into typing
      }
      if (context.aborted || results === null) return null; // a newer keystroke wins; discarded = superseded, ignore
      const names = results.corpus === "tree" ? " · file names only" : "";
      const items = results.items;
      const files = items.map((item): LinkFile => ({ path: item.path, note: /\.md$/i.test(item.path), first: item.link_text }));
      // Which form of each link reaches its file, asked before the list is shown.
      const reaches: Reaches[] = source ? await reachOf(deps.resolver, source, files) : files.map(() => () => true);
      if (context.aborted) return null;
      const total = items.length;
      const options: Completion[] = items.map((item, index) => {
        const isAlias = item.matched === "alias";
        const file = files[index]!;
        const boost = total - index; // keep the server's ranking
        const written = writeLink(file, {}, reaches[index]);
        const unconfirmed = "refused" in written && mayPass(written.refused);
        if ("refused" in written && !unconfirmed) return refusedOption(deps, item.candidate, boost, written.refused, linkName(file));
        return {
          label: item.candidate,
          detail: (isAlias ? `alias → ${item.title ?? item.path}` : item.path) + names,
          type: "text",
          boost,
          apply: (view, _completion, from, to) => {
            if (unconfirmed) return void askAgain(deps, view, file, from, to, isAlias ? item.candidate : undefined);
            const place = isAlias ? { alias: item.candidate, inTable: inTableRow(view.state, from) } : {};
            const link = writeLink(file, place, reaches[index]);
            if ("inner" in link) insertLinkText(view, from, to, link.inner);
          },
        };
      });
      return { from: mode.from, options, filter: false };
    }

    // `#` / `^`: complete against the target note's anchors.
    let path: string | null = null;
    if (mode.target.trim() === "") {
      path = source;
    } else if (source) {
      const [answer] = await deps.resolver.resolve(source, [mode.target.trim()]);
      path = answer?.path ?? null;
    }
    if (!path || context.aborted) return null;
    let anchors;
    try {
      anchors = await deps.ipc.noteAnchors({ path });
    } catch {
      return null;
    }
    if (context.aborted || anchors.kind !== "ready") return null;
    const pool = mode.kind === "heading" ? anchors.value.headings : anchors.value.block_ids;
    const ranked = rankAnchors(pool, mode.query).filter((a) => !a.includes("\n"));
    const total = ranked.length;
    return {
      from: mode.from,
      filter: false,
      options: ranked.map((text, index): Completion => {
        const label = mode.kind === "block" ? `^${text}` : text;
        // A block id has only letters, digits and `-`, and can always be written.
        const refused = mode.kind === "heading" ? headingRefusal(text) : null;
        if (refused) return refusedOption(deps, label, total - index, refused, text);
        return {
          label,
          type: mode.kind === "heading" ? "keyword" : "variable",
          boost: total - index,
          apply: (view, _c, from, to) => insertAnchor(view, from, to, text),
        };
      }),
    };
  };
}

// ---------------------------------------------------------------------------
// Assembly
// ---------------------------------------------------------------------------

/** Everything the editor needs for links, as one extension. The caller owns
 * `resolver` (it must be invalidated on `index://changed`). */
export function linkExtensions(deps: LinkExtensionDeps): Extension[] {
  return [
    resolutionsField,
    addressesField,
    choiceActivity,
    makeLinksPlugin(deps),
    linkTheme,
    autocompletion({
      override: [makeLinkCompletionSource(deps)],
      activateOnTyping: true,
      // Keys come from the command registry (architecture.md §9.3), never from
      // a keymap this extension installs itself.
      defaultKeymap: false,
      icons: false,
      optionClass: (option) => (option.type === REFUSED ? "serat-completion-refused" : ""),
    }),
  ];
}
