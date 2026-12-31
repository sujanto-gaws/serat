// The fenced `sq` block in the editor (task #288; FR-STR-06..09, FR-VIW-01, FR-EDT-04). The widget is one
// of `blockWidgets.ts`'s: outside the selection the fence renders as its result, inside it is raw source.
// The widget only displays; the document is never touched (C-04). The statement runs through
// `QueryRunner`, off the update cycle.

import { syntaxTree } from "@codemirror/language";
import { type EditorState, Facet, type Range, StateEffect } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate, } from "@codemirror/view";

import { SafeWidget } from "@/editor/safeWidget";
import type { SyntaxNode } from "@lezer/common";

import { cellFullText } from "@/editor/queryCellBox";
import { type DrawStep, drawInChunks } from "@/editor/queryDraw";
import { decorateLinks, type Resolved, styleLinks } from "@/editor/queryLinks";
import { linkTargets, type QueryActions, type RenderContext, renderQueryState } from "@/editor/queryRender";
import { ResultFocus } from "@/editor/queryRoving";
import { rowWindows } from "@/editor/queryWindow";
import type { QueryRunner, QueryState } from "@/editor/queryRunner";

export interface QueryHost {
  runner: QueryRunner;
  actions: QueryActions;
  /** The note being edited, for `this`. */
  getPath: () => string | null;
  /** Whether a key press inside a result is the `query.focus` chord, which goes back to the source. */
  isFocusChord?: (event: KeyboardEvent) => boolean;
}

/** Absent (an editor with no query support): `sq` fences stay raw source. */
export const queryHost = Facet.define<QueryHost, QueryHost | null>({ combine: (values) => values[0] ?? null });

/** Above this many cells (rows times columns) a result's rows are drawn in chunks after the next paint
 * (queryDraw.ts), not in the task at hand, which may be the view update handling a key press (NFR-PRF-02).
 * The #290 harness measured 100 and 500 cells in one task as late. */
export const DRAW_INLINE_CELLS = 50;

export interface QueryFence {
  /** The statement: the code of the fence without any list or quote prefix. */
  text: string;
  /** Where it starts in the document. */
  from: number;
  /** The fence's end. */
  to: number;
  /** The pieces of the document the statement is read from, in order (one per line inside a quote or
   * list). */
  parts: Array<{ from: number; to: number }>;
}

/** The statement of a closed ```` ```sq ```` fence, else null. */
export function queryFence(state: EditorState, node: SyntaxNode): QueryFence | null {
  if (node.type.name !== "FencedCode") return null;
  const info = node.getChild("CodeInfo");
  if (!info || state.sliceDoc(info.from, info.to).split(/\s/, 1)[0] !== "sq") return null;
  const parts = node.getChildren("CodeText");
  if (parts.length === 0 || node.getChildren("CodeMark").length < 2) return null; // unclosed or empty: still being typed
  return {
    text: parts.map((part) => state.sliceDoc(part.from, part.to)).join(""),
    from: parts[0].from,
    to: node.to,
    parts: parts.map(({ from, to }) => ({ from, to })),
  };
}

/** The `sq` fences of a callout, each with where its opening fence starts. The parser has taken the `>`
 * prefixes off, so a fence only partly inside the callout is not closed there and is not found. A quote
 * inside the callout stays text, as a nested callout does, and so do its fences. */
export function calloutFences(state: EditorState, quote: SyntaxNode): Array<QueryFence & { open: number }> {
  const out: Array<QueryFence & { open: number }> = [];
  // A loop, not recursion: a callout may hold lists nested thousands deep (#398).
  const cursor = quote.cursor();
  if (!cursor.firstChild()) return out;
  for (let depth = 1; ; ) {
    const name = cursor.name;
    const fence = name === "FencedCode" ? queryFence(state, cursor.node) : null;
    if (fence) out.push({ ...fence, open: cursor.from });
    else if (name !== "Blockquote" && cursor.firstChild()) {
      depth += 1;
      continue;
    }
    while (!cursor.nextSibling()) {
      if (--depth === 0) return out;
      cursor.parent();
    }
  }
}

/** The top-level callout holding `pos`, else null. */
function calloutAt(state: EditorState, pos: number): SyntaxNode | null {
  let node: SyntaxNode | null = syntaxTree(state).resolveInner(pos, 1);
  while (node?.parent && node.parent.type.name !== "Document") node = node.parent;
  if (node?.type.name !== "Blockquote") return null;
  return /^>\s?\[![\w-]+\]/.test(state.doc.lineAt(node.from).text) ? node : null;
}

/** Whether the callout starting at `from` is folded shut, so that nothing in it is drawn (blockWidgets.ts). */
export const calloutFolded = Facet.define<(state: EditorState, from: number) => boolean>();

/** For a block drawn inside a callout's widget: which of the callout's fences it stands for. */
export const calloutSlots = new WeakMap<HTMLElement, number>();

/** The document ranges of `start..end` of the statement. */
function documentRanges(fence: QueryFence, start: number, end: number): Array<[number, number]> {
  const out: Array<[number, number]> = [];
  let at = 0;
  for (const part of fence.parts) {
    const length = part.to - part.from;
    const from = Math.max(start - at, 0);
    const to = Math.min(end - at, length);
    if (from < to) out.push([part.from + from, part.from + to]);
    at += length;
  }
  return out;
}

/** The document position of an offset in the statement; the end of the statement for one past it. */
function documentPosition(fence: QueryFence, offset: number): number {
  return documentRanges(fence, offset, offset + 1)[0]?.[0] ?? fence.parts[fence.parts.length - 1].to;
}

/** The first `sq` fence that ends at or after `pos`, searching no further than `to`. */
function fenceFrom(state: EditorState, pos: number, to = state.doc.length): QueryFence | null {
  let found: QueryFence | null = null;
  syntaxTree(state).iterate({
    from: pos,
    to,
    enter: (node) => {
      if (found) return false;
      if (node.type.name !== "FencedCode") return undefined;
      found = node.to >= pos ? queryFence(state, node.node) : null;
      return false;
    },
  });
  return found;
}

/** The fence a rendered block stands for. */
function fenceOfBlock(view: EditorView, root: HTMLElement): QueryFence | null {
  const slot = calloutSlots.get(root);
  if (slot !== undefined) {
    const box = root.closest<HTMLElement>(".serat-callout");
    const callout = box ? calloutAt(view.state, view.posAtDOM(box)) : null;
    return callout ? (calloutFences(view.state, callout)[slot] ?? null) : null;
  }
  const line = view.state.doc.lineAt(view.posAtDOM(root));
  return fenceFrom(view.state, line.from, line.to);
}

/** `query.focus` from the editor: into the result at or after the caret. A caret in a block's source is
 * first moved past it, so that the block renders. */
export function focusQueryResult(view: EditorView): boolean {
  // The plugin comes with the block widgets: without it (live preview off) no result is drawn to go to.
  if (!view.state.facet(queryHost) || !view.plugin(queryDiagnosticsPlugin)) return false;
  const { doc, selection } = view.state;
  const line = doc.lineAt(selection.main.head);
  const fence = fenceFrom(view.state, line.from);
  if (!fence) return false;
  const callout = calloutAt(view.state, fence.from); // its whole source shows while the caret is in it
  if (callout && view.state.facet(calloutFolded).some((folded) => folded(view.state, callout.from))) return false;
  const first = callout ? doc.lineAt(callout.from).number : doc.lineAt(fence.from).number - 1; // the opening fence
  const last = doc.lineAt(callout ? callout.to : fence.to).number;
  if (line.number >= first && line.number <= last) {
    const out = last < doc.lines ? doc.line(last + 1).from : first > 1 ? doc.line(first - 1).from : null;
    if (out === null) return false;
    view.dispatch({ selection: { anchor: out } });
  }
  const focus = (): boolean => {
    for (const root of view.dom.querySelectorAll<HTMLElement>(".serat-query")) {
      if (fenceOfBlock(view, root)?.from !== fence.from) continue;
      focusers.get(root)?.();
      return true;
    }
    return false;
  };
  if (!focus()) {
    // Outside the rendered viewport: scroll there, then try once more.
    view.dispatch({ effects: EditorView.scrollIntoView(fence.from, { y: "center" }) });
    requestAnimationFrame(() => void focus());
  }
  return true;
}

/** Holds the room the rows will take, so that nothing below the block moves while they are appended: the
 * height of the last draw, else the view's own estimate (queryRender.ts), else one table row per row. */
function reserve(view: HTMLElement, rows: number, remembered: number | null): void {
  const row = "(var(--serat-type-ui-line) + 2 * var(--serat-space-1) + 1px)";
  view.style.minHeight = remembered !== null ? `${remembered}px` : (view.dataset.reserve ?? `calc(${row} * ${rows + 1})`);
}

/** A gallery's estimate, made again from the cards drawn: how many share a line, and how tall one is. */
function refineCards(view: HTMLElement, rows: number): void {
  const cards = [...view.querySelectorAll<HTMLElement>(".serat-query-card")];
  if (!cards[0]?.offsetHeight) return;
  const across = cards.filter((card) => card.offsetTop === cards[0].offsetTop).length;
  view.style.minHeight = `${Math.ceil(rows / across) * cards[0].offsetHeight}px`;
}

const unsubscribers = new WeakMap<HTMLElement, () => void>();
const focusers = new WeakMap<HTMLElement, () => void>();

export class QueryWidget extends SafeWidget {
  constructor(
    private readonly host: QueryHost,
    private readonly text: string,
    private readonly path: string | null,
    /** Inside a list or quote. */
    private readonly nested = false,
  ) {
    super();
  }

  eq(other: QueryWidget): boolean {
    return this.text === other.text && this.path === other.path && this.host === other.host && this.nested === other.nested;
  }

  protected get asText(): string {
    return this.text;
  }

  protected draw(view: EditorView): HTMLElement {
    const root = document.createElement("div");
    root.className = this.nested ? "serat-query serat-query-nested" : "serat-query";
    root.setAttribute("role", "group");
    root.setAttribute("aria-label", "Query result");
    root.tabIndex = -1; // `query.focus` lands here while there is nothing else to focus
    const status = document.createElement("div");
    status.className = "serat-query-status";
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    status.setAttribute("aria-atomic", "true");
    const body = document.createElement("div");
    body.className = "serat-query-body";
    const loading = document.createElement("div");
    loading.className = "serat-query-note";
    loading.textContent = "Running query\u2026";
    body.append(loading);
    root.append(status, body);

    const focus = new ResultFocus(body);
    const fullText = cellFullText(root);
    const toSource = (offset = 0): void => {
      const fence = fenceOfBlock(view, root);
      if (!fence) return;
      view.dispatch({ selection: { anchor: documentPosition(fence, offset) }, scrollIntoView: true });
      view.focus();
    };
    root.addEventListener("keydown", (event) => {
      if (this.host.isFocusChord?.(event)) {
        event.preventDefault();
        event.stopPropagation();
        toSource();
      } else if (event.key === "Escape" && fullText.close()) {
        // The first Escape shuts a cell's full text; the next one is the result's.
        event.preventDefault();
        event.stopPropagation();
      } else if (focus.key(event)) {
        event.preventDefault();
        event.stopPropagation();
      } else if (event.key === "Escape") {
        event.preventDefault();
        view.focus();
      }
    });
    root.addEventListener("focusin", (event) => focus.moved(event.target as HTMLElement));
    focusers.set(root, () => {
      if (!focus.enter()) root.focus();
    });

    let current: QueryState | null = null;
    let shown = "";
    /** Cancels the chunked draw under way. */
    let cancel: (() => void) | null = null;
    /** The latest answer that arrived during it, drawn when it ends: answers that come faster than a draw
     * takes must not keep restarting it. */
    let waiting: QueryState | null = null;
    let alive = true;
    /** What links resolved to, for the rows a windowed table draws later. */
    const known: Resolved = new Map();
    const measure = (): void => void (alive && view.requestMeasure());
    const links = (): void => {
      const shownView = body.querySelector<HTMLElement>(":scope > div > [data-roving]");
      const more = shownView && rowWindows.has(shownView) && current?.answer ? linkTargets(current.answer) : [];
      decorateLinks(body, this.path, this.host.actions, measure, known, more);
    };
    const windowed = (whole: boolean): void => {
      const shownView = body.querySelector<HTMLElement>(":scope > div > [data-roving]");
      const rows = shownView ? rowWindows.get(shownView) : undefined;
      if (!rows) return;
      rows.onInsert = (row) => styleLinks(row, known);
      rows.attach(whole);
    };
    const context: RenderContext = {
      actions: this.host.actions,
      fromPath: this.path,
      text: this.text,
      memory: this.host.runner.memory(this.text, this.path),
      redraw: () => render(),
      sorted: (message) => {
        status.textContent = message ?? status.dataset.said ?? "";
      },
      editQuery: (offset) => toSource(offset),
    };
    const stop = (): void => {
      cancel?.();
      cancel = null;
      body.removeAttribute("aria-busy");
      body.querySelector(":scope > .serat-query-pending")?.remove();
    };
    /** After the rows are all there: the tab stop, the links, the editor's measure. */
    const settled = (kept: ReturnType<ResultFocus["save"]>): void => {
      windowed(true);
      focus.restore(kept);
      links();
      view.requestMeasure();
    };
    const render = (): void => {
      if (!current) return;
      stop();
      fullText.close();
      const answer = current.answer;
      const cells = (answer?.rows.length ?? 0) * Math.max(answer?.columns.length ?? 0, 1);
      const steps: DrawStep[] = [];
      context.later = cells > DRAW_INLINE_CELLS ? steps : undefined;
      const rendered = renderQueryState(current, context);
      // Speaks only when the words change.
      if (status.dataset.said !== rendered.announcement) status.textContent = status.dataset.said = rendered.announcement;
      const drawing = document.createElement("div");
      drawing.append(...rendered.body);
      if (steps.length === 0) {
        const kept = focus.save();
        body.replaceChildren(drawing);
        return settled(kept);
      }
      // Over a result already shown, the new one is built out of sight and swapped in whole: the old rows
      // stay until then. A first draw shows its header and a placeholder, and fills in.
      const behind = body.querySelector("[data-roving]") !== null;
      const shownView = rendered.view!;
      // A windowed table holds its own room: its box has a fixed height and spacers for what is not drawn.
      const window = rowWindows.get(shownView);
      const remembered = context.memory.drawn?.rows === steps.length ? context.memory.drawn.height : null;
      if (behind) {
        drawing.className = "serat-query-pending";
        body.append(drawing);
      } else {
        const kept = focus.save();
        body.replaceChildren(drawing);
        if (!window) reserve(shownView, steps.length, remembered);
        windowed(false);
        focus.restore(kept);
        view.requestMeasure();
      }
      body.setAttribute("aria-busy", "true");
      cancel = drawInChunks(
        steps,
        drawing,
        (done) => {
          if (window) return;
          const table = shownView.querySelector<HTMLTableElement>(":scope > .serat-query-table");
          // What is there, plus the rows to come at the last row's height: steady when rows are alike.
          if (!behind && remembered === null && table) {
            const last = table.rows[table.rows.length - 1];
            shownView.style.minHeight = `${table.offsetHeight + (steps.length - done) * last.offsetHeight}px`;
          } else if (!behind && remembered === null) refineCards(shownView, steps.length);
        },
        () => {
          cancel = null;
          body.removeAttribute("aria-busy");
          const kept = focus.save();
          if (behind) {
            body.firstElementChild!.remove();
            drawing.className = "";
          }
          shownView.style.minHeight = "";
          if (!window) context.memory.drawn = { rows: steps.length, height: shownView.offsetHeight };
          settled(kept);
          if (waiting) {
            current = waiting;
            waiting = null;
            render();
          }
        },
      );
    };
    const draw = (state: QueryState): void => {
      const signature = JSON.stringify(state);
      // A re-run with the same result: no flicker, nothing re-announced. The links may resolve
      // differently now (a draw under way resolves them when it ends).
      if (signature === shown) {
        if (!cancel) links();
        return;
      }
      shown = signature;
      if (cancel) {
        waiting = state;
        return;
      }
      current = state;
      render();
    };
    const unsubscribe = this.host.runner.subscribe(this.text, this.path, draw);
    unsubscribers.set(root, () => {
      alive = false;
      stop();
      unsubscribe();
    });
    return root;
  }

  protected override release(dom: HTMLElement): void {
    unsubscribers.get(dom)?.();
    unsubscribers.delete(dom);
    focusers.delete(dom);
  }

  ignoreEvent(event: Event): boolean {
    return queryIgnores(event);
  }
}

/** Keys pressed in a result are its own. A click on a link or button acts; elsewhere it places the caret
 * and reveals the source. */
export function queryIgnores(event: Event): boolean {
  if (event instanceof KeyboardEvent) return true;
  const target = event.target instanceof Element ? event.target : null;
  // A press on the scrollbar of a windowed table lands on its box, and must not reveal the source.
  if (target?.classList.contains("serat-query-windowed")) return true;
  return target?.closest("a, button") != null;
}

/** The `sq` fences holding a caret. Cost: the caret's ancestors and those blocks' text, never the note. */
function fencesAtCarets(state: EditorState): QueryFence[] {
  const found: QueryFence[] = [];
  const seen = new Set<number>();
  for (const range of state.selection.ranges) {
    for (const side of [-1, 1] as const) {
      let node: SyntaxNode | null = syntaxTree(state).resolveInner(range.head, side);
      while (node && node.type.name !== "FencedCode") node = node.parent;
      if (!node || seen.has(node.from)) continue;
      seen.add(node.from);
      const fence = queryFence(state, node);
      if (fence) found.push(fence);
    }
  }
  return found;
}

/** A reply arrived for a block that holds a caret. */
const queryAnswered = StateEffect.define<null>();

/** Marks the compiler's diagnostics in the raw source of the block(s) holding a caret. */
function diagnosticMarks(view: EditorView): DecorationSet {
  const { state } = view;
  const host = state.facet(queryHost);
  if (!host) return Decoration.none;
  const marks: Range<Decoration>[] = [];
  for (const fence of fencesAtCarets(state)) {
    const answered = host.runner.peek(fence.text, host.getPath());
    if (!answered) continue;
    const error = answered.error;
    const found =
      error && error !== "failed" && error.kind === "sq_compile"
        ? error.diagnostics.map((diagnostic) => ({ diagnostic, kind: "error" }))
        : (answered.answer?.warnings ?? []).flatMap((w) => (w.code === "compiler" ? [{ diagnostic: w.diagnostic, kind: "warning" }] : []));
    for (const { diagnostic, kind } of found) {
      const length = fence.text.length;
      // `span` is `byte_start..byte_end` in UTF-16 units. An empty one (end of input) marks its neighbour.
      const start = Math.min(diagnostic.span.start, Math.max(length - 1, 0));
      const end = Math.min(Math.max(diagnostic.span.end, start + 1), length);
      if (start >= end) continue;
      const mark = Decoration.mark({ class: `serat-query-diagnostic serat-query-diagnostic-${kind}`, attributes: { title: diagnostic.message } });
      for (const [from, to] of documentRanges(fence, start, end)) marks.push(mark.range(from, to));
    }
  }
  return Decoration.set(marks, true);
}

const queryDiagnosticsPlugin = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    private readonly unwatch: (() => void) | undefined;
    constructor(view: EditorView) {
      this.decorations = diagnosticMarks(view);
      // The caret can enter a block while its statement is still running: nothing else redraws then.
      this.unwatch = view.state.facet(queryHost)?.runner.watch((text) => {
        if (fencesAtCarets(view.state).some((fence) => fence.text === text)) view.dispatch({ effects: queryAnswered.of(null) });
      });
    }
    update(update: ViewUpdate): void {
      const answered = update.transactions.some((tr) => tr.effects.some((effect) => effect.is(queryAnswered)));
      if (update.docChanged || update.selectionSet || answered) this.decorations = diagnosticMarks(update.view);
    }
    destroy(): void {
      this.unwatch?.();
    }
  },
  { decorations: (plugin) => plugin.decorations },
);

const queryTheme = EditorView.baseTheme({
  ".serat-query": {
    padding: "var(--serat-space-2) 0", // never a margin: CodeMirror does not measure one on a block widget
    fontFamily: "var(--serat-font-ui)",
    fontSize: "var(--serat-type-ui-size)",
    lineHeight: "var(--serat-type-ui-line)",
    color: "var(--serat-text-primary)",
    whiteSpace: "normal",
    position: "relative", // holds a cell's full-text box
    containerType: "inline-size",
  },
  ".serat-query-status, .serat-query-hidden": { position: "absolute", width: "1px", height: "1px", overflow: "hidden", clip: "rect(0 0 0 0)", whiteSpace: "nowrap" },
  ".serat-query-scroll": { overflowX: "auto" },
  // A redraw being built behind the result shown: laid out at the block's width, neither seen nor read.
  ".serat-query-body": { position: "relative" },
  ".serat-query-pending": { position: "absolute", top: "0", left: "0", right: "0", height: "0", overflow: "hidden", visibility: "hidden" },
  ".serat-query table": { borderCollapse: "collapse" },
  ".serat-query th, .serat-query td": {
    border: "1px solid var(--serat-border-hairline)",
    padding: "var(--serat-space-1) var(--serat-space-2)",
    textAlign: "left",
    verticalAlign: "top",
  },
  ".serat-query th": { fontWeight: "var(--serat-type-ui-medium-weight)" },
  // The result table is ruled horizontally only; the month grid keeps its boxes.
  ".serat-query .serat-query-table th, .serat-query .serat-query-table td": { border: "0", borderBottom: "1px solid var(--serat-border-hairline)" },
  ".serat-query .serat-query-table thead th": { borderBottomColor: "var(--serat-border-strong)" },
  ".serat-query .serat-query-today .serat-query-day": { borderTop: "2px solid var(--serat-accent-interactive)" },
  // A long table (queryWindow.ts): its own scroll box, one row to a line, the header held at the top.
  ".serat-query .serat-query-windowed": { height: "calc(var(--serat-type-ui-line) * 24)", overflow: "auto", overflowAnchor: "none" },
  ".serat-query .serat-query-windowed th, .serat-query .serat-query-windowed td": { whiteSpace: "nowrap" },
  ".serat-query .serat-query-windowed thead th": {
    position: "sticky",
    top: "0",
    zIndex: "1",
    background: "var(--serat-surface)",
    boxShadow: "inset 0 -1px 0 var(--serat-border-strong)", // a collapsed border does not move with it
  },
  // Padding and as much negative margin: the cut leaves room for a link's focus ring.
  ".serat-query-cut": {
    maxWidth: "32em",
    overflow: "hidden",
    textOverflow: "ellipsis",
    whiteSpace: "nowrap",
    padding: "var(--serat-space-1) var(--serat-space-2)",
    margin: "calc(-1 * var(--serat-space-1)) calc(-1 * var(--serat-space-2))",
  },
  ".serat-query-full": {
    position: "absolute",
    zIndex: "2",
    boxSizing: "border-box",
    width: "max-content",
    maxWidth: "min(32em, 100%)",
    maxHeight: "calc(var(--serat-type-ui-line) * 12)",
    overflow: "hidden",
    overflowWrap: "anywhere",
    padding: "var(--serat-space-1) var(--serat-space-2)",
    background: "var(--serat-surface-overlay)",
    boxShadow: "var(--serat-elevation-overlay)",
    border: "1px solid var(--serat-border-hairline)",
    borderRadius: "var(--serat-radius-md)",
  },
  ".serat-query-windowed tr[data-line]": { height: "var(--query-row, auto)" },
  ".serat-query .serat-query-windowed .serat-query-spacer td": { padding: "0", border: "0" },
  // The column-width row: no height, not seen. Not `visibility: collapse`, which engines treat differently,
  // nor `display: none`, which would take its widths away.
  ".serat-query .serat-query-sizer td": { paddingTop: "0", paddingBottom: "0", border: "0", lineHeight: "0", visibility: "hidden" },
  ".serat-query-sizer .serat-query-cut": { height: "0", paddingTop: "0", paddingBottom: "0", marginTop: "0", marginBottom: "0" },
  ".serat-query-uncoerced": { color: "var(--serat-text-secondary)", textDecoration: "underline dotted" },
  ".serat-query-code": { fontFamily: "var(--serat-font-mono)" },
  ".serat-query th.serat-query-num, .serat-query td.serat-query-num": { textAlign: "right", fontVariantNumeric: "tabular-nums" },
  ".serat-query-list": { margin: "0", paddingLeft: "var(--serat-space-5)" },
  ".serat-query-field": { marginLeft: "var(--serat-space-2)" },
  ".serat-query-field-name, .serat-query-note, .serat-query-day": { color: "var(--serat-text-secondary)" },
  ".serat-query-group": { fontWeight: "var(--serat-type-ui-medium-weight)" },
  ".serat-query-board": { display: "flex", gap: "var(--serat-space-3)", alignItems: "flex-start" },
  ".serat-query-column": {
    flex: "0 0 16em",
    background: "var(--serat-surface-raised)",
    border: "1px solid var(--serat-border-hairline)",
    borderRadius: "var(--serat-radius-md)",
    padding: "var(--serat-space-2)",
  },
  ".serat-query-month": { width: "100%", tableLayout: "fixed" },
  ".serat-query-month td ul": { listStyle: "none", paddingLeft: "0" },
  ".serat-query-nav": { display: "flex", gap: "var(--serat-space-2)" },
  ".serat-query-nav button, .serat-query-more, .serat-query-edit": {
    font: "inherit",
    color: "var(--serat-text-primary)",
    background: "var(--serat-surface-raised)",
    border: "1px solid var(--serat-border-input)",
    borderRadius: "var(--serat-radius-sm)",
    cursor: "pointer",
  },
  '.serat-query-nav button[aria-disabled="true"]': { color: "var(--serat-text-tertiary)", cursor: "default" },
  ".serat-query-sort": { font: "inherit", color: "inherit", background: "none", border: "0", padding: "0", cursor: "pointer" },
  ".serat-query-chevron": {
    display: "inline-block",
    width: "0.35em",
    height: "0.35em",
    marginLeft: "var(--serat-space-2)",
    borderRight: "1.5px solid currentColor",
    borderBottom: "1.5px solid currentColor",
    transform: "rotate(45deg)", // points down
    visibility: "hidden",
  },
  ".serat-query th:hover .serat-query-chevron, .serat-query th:focus-within .serat-query-chevron": {
    visibility: "visible",
    color: "var(--serat-text-tertiary)",
  },
  ".serat-query th[aria-sort] .serat-query-chevron": { visibility: "visible", color: "inherit" },
  '.serat-query th[aria-sort="ascending"] .serat-query-chevron': { transform: "rotate(-135deg)" },
  ".serat-query-day-full": { position: "absolute", width: "1px", height: "1px", overflow: "hidden", clip: "rect(0 0 0 0)", whiteSpace: "nowrap" },
  ".serat-query-excerpt": {
    margin: "var(--serat-space-1) 0",
    padding: "var(--serat-space-1) var(--serat-space-2)",
    background: "var(--serat-surface-sunken)",
    fontFamily: "var(--serat-font-mono)",
    overflowX: "auto",
    whiteSpace: "pre",
  },
  ".serat-query-underline": { textDecoration: "underline wavy var(--serat-accent-error)" },
  ".serat-query-nested": { paddingLeft: "var(--serat-space-5)" },
  ".serat-query-gallery": {
    listStyle: "none",
    margin: "0",
    padding: "0",
    display: "grid",
    gridTemplateColumns: "repeat(auto-fill, minmax(12em, 1fr))",
    gap: "var(--serat-space-3)",
  },
  ".serat-query-card": {
    border: "1px solid var(--serat-border-hairline)",
    borderRadius: "var(--serat-radius-md)",
    padding: "var(--serat-space-2)",
    minWidth: "0",
  },
  ".serat-query-cover": {
    aspectRatio: "4 / 3",
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    overflow: "hidden",
    background: "var(--serat-surface-sunken)",
    marginBottom: "var(--serat-space-2)",
    textAlign: "center",
  },
  ".serat-query-cover img": { width: "100%", height: "100%", objectFit: "contain" },
  ".serat-query-cover-title": { fontFamily: "var(--serat-font-prose)", fontSize: "1.4em", padding: "var(--serat-space-2)" },
  ".serat-query-link": { color: "var(--serat-text-link)", cursor: "pointer" },
  ".serat-query .serat-query-link.serat-query-unresolved": { color: "var(--serat-unresolved-link)", textDecoration: "underline dotted" },
  ".serat-query a:focus-visible, .serat-query button:focus-visible, .serat-query [tabindex]:focus-visible": {
    outline: "2px solid var(--serat-border-focus)",
    outlineOffset: "var(--serat-focus-ring-offset)",
  },
  ".serat-query-warning, .serat-query-refusal": {
    borderLeft: "3px solid var(--serat-accent-secondary)",
    background: "var(--serat-accent-secondary-bg)",
    padding: "var(--serat-space-1) var(--serat-space-2)",
    marginTop: "var(--serat-space-1)",
  },
  ".serat-query-refusal": { borderLeftColor: "var(--serat-accent-error)", background: "var(--serat-accent-error-bg)" },
  ".serat-query-diagnostic": { textDecoration: "underline wavy var(--serat-accent-error)" },
  ".serat-query-diagnostic-warning": { textDecorationColor: "var(--serat-accent-secondary)" },
  // Last: a container rule adds no specificity, so it wins only by coming after the rules it overrides.
  "@container (max-width: 31.99em)": {
    ".serat-query-board": { flexDirection: "column", alignItems: "stretch" },
    ".serat-query-column": { flex: "0 0 auto" },
    ".serat-query-gallery": { gridTemplateColumns: "1fr" },
    // The month as an agenda: only days with rows, each a dated heading and its list.
    ".serat-query-month, .serat-query-month tbody, .serat-query-month tr, .serat-query-month td, .serat-query-month caption": { display: "block" },
    ".serat-query .serat-query-month thead, .serat-query .serat-query-month td:not(:has(ul))": { display: "none" },
    ".serat-query .serat-query-month td": { border: "0" },
    ".serat-query-day-number": { display: "none" },
    ".serat-query-day-full": { position: "static", width: "auto", height: "auto", overflow: "visible", clip: "auto" },
  },
});

export function queryBlockExtension(): [typeof queryDiagnosticsPlugin, typeof queryTheme] {
  return [queryDiagnosticsPlugin, queryTheme];
}
