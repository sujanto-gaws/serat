// The fenced `sq` block in the editor (task #288; FR-STR-06..09, FR-VIW-01, FR-EDT-04). The widget is one
// of `blockWidgets.ts`'s: outside the selection the fence renders as its result, inside it is raw source.
// The widget only displays; the document is never touched (C-04). The statement runs through
// `QueryRunner`, off the update cycle.

import { syntaxTree } from "@codemirror/language";
import { type EditorState, Facet, type Range, StateEffect } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate, WidgetType } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";

import { type QueryActions, renderQueryState } from "@/editor/queryRender";
import type { QueryRunner, QueryState } from "@/editor/queryRunner";

export interface QueryHost {
  runner: QueryRunner;
  actions: QueryActions;
  /** The note being edited, for `this`. */
  getPath: () => string | null;
}

/** Absent (an editor with no query support): `sq` fences stay raw source. */
export const queryHost = Facet.define<QueryHost, QueryHost | null>({ combine: (values) => values[0] ?? null });

/** Above this many cells (rows times columns) a cached answer is drawn after the current task, not inside
 * the view update that may be handling a key press (NFR-PRF-02). The bound is not yet measured: task #290
 * measures it in bench/editor-latency. */
export const DRAW_INLINE_CELLS = 500;

/** The statement of a closed ```` ```sq ```` fence and where it starts, else null. */
export function queryFence(state: EditorState, node: SyntaxNode): { text: string; from: number } | null {
  if (node.type.name !== "FencedCode") return null;
  const info = node.getChild("CodeInfo");
  if (!info || state.sliceDoc(info.from, info.to).split(/\s/, 1)[0] !== "sq") return null;
  const code = node.getChild("CodeText");
  if (!code || node.getChildren("CodeMark").length < 2) return null; // unclosed or empty: still being typed
  return { text: state.sliceDoc(code.from, code.to), from: code.from };
}

const unsubscribers = new WeakMap<HTMLElement, () => void>();

export class QueryWidget extends WidgetType {
  constructor(
    private readonly host: QueryHost,
    private readonly text: string,
    private readonly path: string | null,
  ) {
    super();
  }

  eq(other: QueryWidget): boolean {
    return this.text === other.text && this.path === other.path && this.host === other.host;
  }

  toDOM(view: EditorView): HTMLElement {
    const root = document.createElement("div");
    root.className = "serat-query";
    root.setAttribute("role", "group");
    root.setAttribute("aria-label", "Query result");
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
    root.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        view.focus();
      }
    });

    const month = { value: null as string | null };
    let shown = "";
    let pending: ReturnType<typeof setTimeout> | null = null;
    const draw = (state: QueryState): void => {
      const signature = JSON.stringify(state);
      if (signature === shown) return; // a re-run with the same result: no flicker, nothing re-announced
      shown = signature;
      const active = (root.getRootNode() as Document | ShadowRoot).activeElement;
      const focusable = () => [...body.querySelectorAll<HTMLElement>("a, button")];
      const focused = active ? focusable().indexOf(active as HTMLElement) : -1;
      const rendered = renderQueryState(state, { actions: this.host.actions, fromPath: this.path, month });
      body.replaceChildren(...rendered.body);
      // Speaks only when the words change.
      if (status.textContent !== rendered.announcement) status.textContent = rendered.announcement;
      if (focused >= 0) focusable()[focused]?.focus();
      view.requestMeasure();
    };
    let subscribing = true;
    const unsubscribe = this.host.runner.subscribe(this.text, this.path, (state) => {
      if (pending !== null) clearTimeout(pending);
      pending = null;
      const cells = (state.answer?.rows.length ?? 0) * Math.max(state.answer?.columns.length ?? 0, 1);
      if (subscribing && cells > DRAW_INLINE_CELLS) pending = setTimeout(() => draw(state), 0);
      else draw(state);
    });
    subscribing = false;
    unsubscribers.set(root, () => {
      if (pending !== null) clearTimeout(pending);
      unsubscribe();
    });
    return root;
  }

  destroy(dom: HTMLElement): void {
    unsubscribers.get(dom)?.();
    unsubscribers.delete(dom);
  }

  /** Links and buttons are the widget's own (click and Enter); elsewhere a click places the caret and
   * reveals the source. */
  ignoreEvent(event: Event): boolean {
    const target = event.target instanceof Element ? event.target : null;
    return target?.closest("a, button") != null;
  }
}

/** The `sq` fences holding a caret. Cost: the caret's ancestors and those blocks' text, never the note. */
function fencesAtCarets(state: EditorState): Array<{ text: string; from: number }> {
  const found: Array<{ text: string; from: number }> = [];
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
      marks.push(
        Decoration.mark({ class: `serat-query-diagnostic serat-query-diagnostic-${kind}`, attributes: { title: diagnostic.message } }).range(
          fence.from + start,
          fence.from + end,
        ),
      );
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
    containerType: "inline-size",
  },
  ".serat-query-status, .serat-query-hidden": { position: "absolute", width: "1px", height: "1px", overflow: "hidden", clip: "rect(0 0 0 0)", whiteSpace: "nowrap" },
  ".serat-query-scroll": { overflowX: "auto" },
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
  ".serat-query-nav button": {
    font: "inherit",
    color: "var(--serat-text-primary)",
    background: "var(--serat-surface-raised)",
    border: "1px solid var(--serat-border-input)",
    borderRadius: "var(--serat-radius-sm)",
    cursor: "pointer",
  },
  '.serat-query-nav button[aria-disabled="true"]': { color: "var(--serat-text-tertiary)", cursor: "default" },
  ".serat-query-link": { color: "var(--serat-text-link)", cursor: "pointer" },
  ".serat-query a:focus-visible, .serat-query button:focus-visible": { outline: "2px solid var(--serat-border-focus)", outlineOffset: "1px" },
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
  },
});

export function queryBlockExtension(): [typeof queryDiagnosticsPlugin, typeof queryTheme] {
  return [queryDiagnosticsPlugin, queryTheme];
}
