// Task #288: the fenced `sq` block widget (FR-STR-06..10, FR-VIW-01, US-11/US-12/US-13, NFR-PRF-02/05). The
// document is never touched and nothing here evaluates a query (C-03, C-04): answers are fixtures.

import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { blockWidgetsExtension } from "@/editor/blockWidgets";
import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { DRAW_INLINE_CELLS, queryHost, type QueryHost } from "@/editor/queryBlock";
import { CHUNK_BATCH } from "@/editor/queryDraw";
import { type RenderContext, renderQueryState } from "@/editor/queryRender";
import { sortRows } from "@/editor/querySort";
import { QUERY_SETTLE_MS, QueryRunner, type QueryState } from "@/editor/queryRunner";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { IndexStatus } from "@/ipc/generated/IndexStatus";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import type { QueryArgs } from "@/ipc/generated/QueryArgs";
import type { QueryColumnKind } from "@/ipc/generated/QueryColumnKind";
import type { QueryRow } from "@/ipc/generated/QueryRow";
import type { QueryValue } from "@/ipc/generated/QueryValue";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";
import type { QueryIpcAdapter } from "@/ipc/queryAdapter";

const SQ = "from type:project\nselect title, due";
const DOC = `intro\n\n\`\`\`sq\n${SQ}\n\`\`\`\n\nend`;
const INSIDE = DOC.indexOf("select");

function row(values: QueryValue[], extra: Partial<QueryRow> = {}, path: string | null = "a.md"): QueryRow {
  return {
    source: path === null ? null : { path, patchable: true },
    task_id: null,
    group: null,
    date: null,
    cells: values.map((value) => ({ value, anchor: null })),
    ...extra,
  };
}

function answer(columns: Array<[string, QueryColumnKind]>, rows: QueryRow[], extra: Partial<QueryAnswer> = {}): QueryAnswer {
  return {
    columns: columns.map(([name, kind]) => ({ name, kind })),
    rows,
    view: { kind: "table", grouped: false, dated: false },
    truncated: false,
    warnings: [],
    ...extra,
  };
}

const PROJECTS = answer(
  [["title", "text"], ["due", "date"], ["n", "num"], ["done", "bool"], ["who", "list"]],
  [row(["Alpha", "2026-03-04", 3, false, ["[[Ann|Annie]]", "Bo"]]), row(["Beta", null, null, null, null], {}, "b.md")],
);

function context() {
  const actions = { openPath: vi.fn<(path: string) => void>(), openLink: vi.fn<(target: string, from: string | null) => void>() };
  return { actions, fromPath: "q.md", text: SQ, memory: { month: null, sort: null, openDays: new Set<string>() }, redraw: () => {} } as RenderContext & { actions: typeof actions };
}

function render(state: Partial<QueryState>, ctx = context()) {
  const root = document.createElement("div");
  const draw = () => {
    const drawn = renderQueryState({ answer: null, error: null, ...state }, ctx);
    root.replaceChildren(...drawn.body);
    return drawn;
  };
  ctx.redraw = draw;
  const out = draw();
  return { root, announcement: out.announcement, ctx };
}

const texts = (root: Element, selector: string) => [...root.querySelectorAll(selector)].map((n) => n.textContent);

describe("rendering an answer", () => {
  it("draws a table with column semantics, cells by kind and links", () => {
    const { root, ctx, announcement } = render({ answer: PROJECTS });
    expect(texts(root, "thead th[scope=col]")).toEqual(["title", "due", "n", "done", "who"]);
    expect(texts(root, "tbody tr:first-child td")).toEqual(["Alpha", "2026-03-04", "3", "\u2717false", "Annie, Bo"]);
    expect(texts(root, "tbody tr:last-child td")).toEqual(["Beta", "", "", "", ""]); // missing is blank, never false
    expect(root.querySelector("time")!.dateTime).toBe("2026-03-04");
    expect(root.querySelector("thead th:nth-child(3)")!.className).toBe("serat-query-num");
    expect(root.querySelector("tbody td:nth-child(3)")!.className).toBe("serat-query-num");
    const [alpha, annie] = root.querySelectorAll("a");
    alpha.click();
    annie.click();
    expect(ctx.actions.openPath).toHaveBeenCalledWith("a.md");
    expect(ctx.actions.openLink).toHaveBeenCalledWith("Ann", "q.md");
    expect(announcement).toBe("Query result: 2 rows.");
  });

  it("never parses a value as markup, and a grouped-by-clause row has no link", () => {
    const { root } = render({ answer: answer([["title", "text"]], [row(["<img src=x>"], {}, null)]) });
    expect(root.querySelector("img, a")).toBeNull();
    expect(root.textContent).toContain("<img src=x>");
  });

  it("draws a list", () => {
    const { root } = render({ answer: { ...PROJECTS, view: { kind: "list", grouped: false, dated: false } } });
    expect(root.querySelectorAll("ul > li")).toHaveLength(2);
    expect(root.querySelector("li")!.textContent).toContain("Alpha due: 2026-03-04");
    expect(root.querySelector("li:last-child")!.textContent).toBe("Beta");
  });

  it("draws a board with one column per group", () => {
    const rows = [row(["A"], { group: "open" }), row(["B"], { group: null }), row(["C"], { group: "open" })];
    const { root } = render({ answer: answer([["title", "text"]], rows, { view: { kind: "board", grouped: true, dated: false } }) });
    expect(texts(root, "section .serat-query-group")).toEqual(["open (2)", "No value (1)"]);
    expect(texts(root, "section:first-child li")).toEqual(["A", "C"]);
  });

  it("groups a table's rows when the view groups them", () => {
    const rows = [row(["A"], { group: "x" }), row(["B"], { group: "y" })];
    const { root } = render({ answer: answer([["title", "text"]], rows, { view: { kind: "table", grouped: true, dated: false } }) });
    expect(texts(root, "th[scope=rowgroup]")).toEqual(["x (1)", "y (1)"]);
  });

  it("draws a calendar month grid, moves between months and lists undated rows", () => {
    const rows = [row(["Mar"], { date: "2001-03-04" }), row(["May"], { date: "2001-05-01" }), row(["None"])];
    const ctx = context();
    const { root } = render({ answer: answer([["title", "text"]], rows, { view: { kind: "calendar", grouped: false, dated: true } }) }, ctx);
    expect(root.querySelector("caption")!.textContent).toBe("May 2001"); // nothing from today on: the last
    expect(root.textContent).toContain("1 row without a date");
    const [previous, next] = root.querySelectorAll("button");
    expect(next.getAttribute("aria-disabled")).toBe("true");
    previous.click();
    expect(root.querySelector("caption")!.textContent).toBe("March 2001");
    expect(ctx.memory.month).toBe("2001-03");
    // 1 March 2001 was a Thursday: three blank cells, then the 4th ends the first week.
    const week = root.querySelector("tbody tr")!.querySelectorAll("td");
    expect(week[3].textContent).toBe("11 March 2001"); // the number shown, then the full date for the cell label
    expect(week[6].textContent).toBe("44 March 2001Mar");
  });

  it("marks today in the calendar", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2001, 2, 4, 12));
    const { root } = render({ answer: answer([["title", "text"]], [row(["T"], { date: "2001-03-09" })], { view: { kind: "calendar", grouped: false, dated: true } }) });
    const today = root.querySelectorAll("[aria-current=date]");
    expect(today).toHaveLength(1);
    expect(today[0].querySelector(".serat-query-day-number")!.textContent).toBe("4");
    expect(today[0].className).toBe("serat-query-today");
    vi.useRealTimers();
  });

  it("shows uncoerced and bool values in list items", () => {
    const bad = row(["Alpha", null, true]);
    bad.cells[1].anchor = { note_id: 1, base_hash: "h", field_id: 1, raw: "soon", count: 1 };
    const { root } = render({
      answer: answer([["title", "text"], ["due", "date"], ["done", "bool"]], [bad], { view: { kind: "list", grouped: false, dated: false } }),
    });
    expect(texts(root, "li .serat-query-field")).toEqual(["due: soon (not a date)", "done: \u2713true"]);
    expect(root.querySelector("li .serat-query-uncoerced")!.getAttribute("title")).toBe("not a date");
  });

  it("says when rows were cut, and when there are none", () => {
    expect(render({ answer: { ...PROJECTS, truncated: true } }).root.textContent).toContain("Showing the first 2 of at least 3 rows. Narrow the query or add limit to choose which.");
    expect(render({ answer: answer([["title", "text"]], []) }).root.textContent).toBe("No rows match this query.");
  });

  it("shows warnings under the result", () => {
    const span = { start: 0, end: 4 };
    const { root } = render({
      answer: {
        ...PROJECTS,
        warnings: [
          { code: "expensive", estimate: 1234567 },
          { code: "unresolved-link", targets: ["x", "y"] },
          { code: "compiler", diagnostic: { code: "undeclared-field", message: "no type declares due", byte_start: 0, byte_end: 4, span } },
        ],
      },
    });
    expect(texts(root, ".serat-query-warning")).toEqual([
      "This query is costly: about 1,200,000 index lookups. It still ran. Narrowing from to a type or folder makes it cheaper.",
      "No note or file found for [[x]], [[y]], so they matched nothing.",
      "no type declares due",
    ]);
    expect(root.querySelector("code")!.textContent).toBe("from");
    expect(root.firstElementChild!.className).toBe("serat-query-warning"); // above the view
  });

  it("announces every warning, and shows at most three unresolved targets", () => {
    const span = { start: 0, end: 1 };
    const { announcement } = render({
      answer: {
        ...PROJECTS,
        warnings: [
          { code: "unresolved-link", targets: ["a", "b", "c", "d"] },
          { code: "compiler", diagnostic: { code: "undeclared-field", message: "note", byte_start: 0, byte_end: 1, span } },
        ],
      },
    });
    expect(announcement).toBe("Query result: 2 rows. No note or file found for [[a]], [[b]], [[c]] +1, so they matched nothing. note");
  });

  it("adds a note column when no column names the row, or the name is itself a link", () => {
    for (const [name, value] of [["status", "open"], ["title", "[[Other]]"]] as const) {
      const ctx = context();
      const { root } = render({ answer: answer([[name, "text"]], [row([value], {}, "dir/a.md")]) }, ctx);
      expect(texts(root, "thead th")).toEqual(["Note", name]);
      root.querySelector<HTMLAnchorElement>("tbody td a")!.click();
      expect(ctx.actions.openPath).toHaveBeenCalledWith("dir/a.md");
      expect(root.querySelectorAll("tbody td")).toHaveLength(2);
    }
  });

  it("right-aligns numeric strings under any, shows an uncoerced literal, and places a timed date", () => {
    const bad = row([null, "12"]);
    bad.cells[0].anchor = { note_id: 1, base_hash: "h", field_id: 1, raw: "soon", count: 1 };
    const { root } = render({ answer: answer([["due", "date"], ["n", "any"]], [bad, row([null, "0x10"])]) });
    expect(root.querySelector(".serat-query-uncoerced")!.getAttribute("title")).toBe("not a date");
    expect(root.querySelector(".serat-query-uncoerced")!.textContent).toBe("soon (not a date)");
    expect(root.querySelectorAll("td.serat-query-num")).toHaveLength(1);
    const month = render({
      answer: answer([["title", "text"]], [row(["T"], { date: "2001-03-04T09:00" })], { view: { kind: "calendar", grouped: false, dated: true } }),
    });
    expect(month.root.querySelector("caption")!.textContent).toBe("March 2001");
    expect(month.root.textContent).not.toContain("without a date");
  });

  it("renders each refusal as the block's body", () => {
    const said = (error: QueryState["error"]) => render({ error }).root.textContent;
    expect(said({ kind: "expensive", estimate: 712345 })).toContain("Not run: this query would take about 710,000 index lookups");
    expect(said({ kind: "index_unavailable", state: { kind: "rebuilding", reason: "corrupt", done: 1, total: 2, walk_complete: true } })).toBe("Repairing the index. Results appear when it finishes.");
    expect(said({ kind: "index_unavailable", state: { kind: "unavailable", message: "disk full", path: "p" } })).toBe("Results are unavailable: disk full");
    expect(said({ kind: "index_unavailable", state: { kind: "ready", note_count: 1 } as never })).toContain("could not be read");
    expect(said({ kind: "types_updating", message: "x" })).toContain("Types are updating");
    expect(said({ kind: "index_unavailable", state: { kind: "opening" } })).toContain("Opening index");
    expect(said({ kind: "vault_not_found", path: "p" })).toBe("The query could not be run.");
    expect(said("failed")).toBe("The query could not be run.");
    const diagnostic = { code: "syntax-error", message: "expected a source", byte_start: 0, byte_end: 1, span: { start: 0, end: 1 } };
    expect(said({ kind: "sq_compile", diagnostics: [diagnostic] })).toBe("This query has an error, so nothing ran.expected a sourceLine 1, column 1from type:projectEdit query");
    const stale = render({ answer: PROJECTS, error: { kind: "types_updating", message: "x" } }).root;
    expect(stale.textContent).toContain("These rows are from before the change.");
    expect(stale.querySelector("table")).not.toBeNull();
  });
});

describe("QueryRunner", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const settle = () => vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);

  it("runs a block after it settles, caches it, and re-runs once per burst of index changes", async () => {
    const query = vi.fn().mockResolvedValue(PROJECTS);
    const runner = new QueryRunner({ query });
    const first = vi.fn();
    const off = runner.subscribe(SQ, "q.md", first);
    expect(query).not.toHaveBeenCalled();
    await settle();
    expect(query).toHaveBeenCalledExactlyOnceWith({ text: SQ, this_path: "q.md" });
    expect(first).toHaveBeenLastCalledWith({ answer: PROJECTS, error: null });

    const second = vi.fn();
    runner.subscribe(SQ, "q.md", second);
    expect(second).toHaveBeenCalledOnce();
    await settle();
    expect(query).toHaveBeenCalledTimes(1);

    runner.invalidate();
    runner.invalidate();
    runner.invalidate();
    await settle();
    expect(query).toHaveBeenCalledTimes(2);
    off();
  });

  it("does not run what nothing shows until it is shown again", async () => {
    const query = vi.fn().mockResolvedValue(PROJECTS);
    const runner = new QueryRunner({ query });
    const off = runner.subscribe(SQ, null, vi.fn());
    await settle();
    off();
    runner.invalidate();
    await settle();
    expect(query).toHaveBeenCalledTimes(1);
    const again = vi.fn();
    runner.subscribe(SQ, null, again);
    expect(again).toHaveBeenCalledOnce(); // the old rows at once
    await settle();
    expect(query).toHaveBeenCalledTimes(2);
  });

  it("runs again after a change that arrived mid-run, and drops replies after a reset", async () => {
    const replies: Array<(a: QueryAnswer) => void> = [];
    const query = vi.fn(() => new Promise<QueryAnswer>((resolve) => replies.push(resolve)));
    const runner = new QueryRunner({ query });
    const listener = vi.fn();
    runner.subscribe(SQ, null, listener);
    await settle();
    runner.invalidate();
    replies[0](PROJECTS);
    await settle();
    expect(query).toHaveBeenCalledTimes(2);
    runner.reset();
    replies[1](PROJECTS);
    await settle();
    expect(listener).toHaveBeenCalledOnce();
    expect(runner.peek(SQ, null)).toBeNull();
  });

  it("keeps rows through types_updating only, and retries an unavailable index on ready", async () => {
    const query = vi
      .fn()
      .mockResolvedValueOnce(PROJECTS)
      .mockRejectedValueOnce({ kind: "types_updating", message: "x" })
      .mockRejectedValueOnce({ kind: "index_unavailable", state: { kind: "opening" } })
      .mockResolvedValue(PROJECTS);
    const runner = new QueryRunner({ query });
    runner.subscribe(SQ, null, vi.fn());
    await settle();
    runner.invalidate();
    await settle();
    expect(runner.peek(SQ, null)!.answer).toBe(PROJECTS);
    runner.invalidate();
    await settle();
    expect(runner.peek(SQ, null)!.answer).toBeNull();
    runner.indexReady();
    await settle();
    expect(runner.peek(SQ, null)).toEqual({ answer: PROJECTS, error: null });
  });
});

describe("in the editor state", () => {
  const views: EditorView[] = [];
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    views.splice(0).forEach((v) => v.destroy());
    vi.useRealTimers();
    vi.restoreAllMocks();
  });
  const settle = () => vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);

  function open(query: (args: QueryArgs) => Promise<QueryAnswer>, doc = DOC, anchor = 0) {
    const host: QueryHost = { runner: new QueryRunner({ query }), actions: context().actions, getPath: () => "q.md" };
    const state = EditorState.create({ doc, selection: { anchor }, extensions: [seratMarkdown(), queryHost.of(host), blockWidgetsExtension()] });
    ensureSyntaxTree(state, state.doc.length, 5000);
    const view = new EditorView({ state, parent: document.body });
    views.push(view);
    view.dispatch({ selection: { anchor: anchor === 0 ? 1 : anchor } });
    return view;
  }
  const block = (view: EditorView) => view.dom.querySelector<HTMLElement>(".serat-query");
  const move = (view: EditorView, anchor: number) => view.dispatch({ selection: { anchor } });

  it("renders the fence outside the selection, raw source inside it, and never touches the text", async () => {
    const query = vi.fn().mockResolvedValue(PROJECTS);
    const view = open(query);
    expect(block(view)!.textContent).toContain("Running query");
    await settle();
    expect(block(view)!.querySelector("table")).not.toBeNull();
    expect(block(view)!.querySelector("[aria-live=polite]")!.textContent).toBe("Query result: 2 rows.");
    move(view, INSIDE);
    expect(block(view)).toBeNull();
    expect(view.state.doc.toString()).toBe(DOC);
  });

  it("asks nothing while the block is typed in, and once for the settled text", async () => {
    const query = vi.fn().mockResolvedValue(PROJECTS);
    const view = open(query, DOC, INSIDE);
    let at = DOC.indexOf("title, due") + "title, due".length;
    for (const char of ", owner") {
      view.dispatch({ changes: { from: at, insert: char }, selection: { anchor: ++at } });
      await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS * 2);
    }
    expect(query).not.toHaveBeenCalled();
    move(view, 0);
    await settle();
    expect(query).toHaveBeenCalledExactlyOnceWith({ text: `${SQ}, owner`, this_path: "q.md" });
  });

  it("keeps the widget's DOM and asks nothing while typing elsewhere", async () => {
    const query = vi.fn().mockResolvedValue(PROJECTS);
    const view = open(query);
    await settle();
    const before = block(view);
    for (const char of "abc") view.dispatch({ changes: { from: 0, insert: char } });
    await settle();
    expect(block(view)).toBe(before);
    expect(query).toHaveBeenCalledTimes(1);
  });

  // Task #309 (NFR-PRF-02): a large result is drawn in chunks, each after a painted frame.
  const rowsOf = (n: number, mark = "t") => answer([["title", "text"], ["n", "num"]], Array.from({ length: n }, (_, i) => row([`${mark}${i}`, i])));
  const drawn = (view: EditorView) => [...block(view)!.querySelectorAll(".serat-query-body > div:not(.serat-query-pending) tbody tr")].map((tr) => tr.children[0].textContent);
  const prefix = (n: number, mark = "t") => Array.from({ length: n }, (_, i) => `${mark}${i}`);
  const busy = (view: EditorView) => block(view)!.querySelector(".serat-query-body")!.getAttribute("aria-busy");
  /** One frame and the task after its paint. */
  const chunk = (): void => {
    vi.advanceTimersToNextFrame();
    vi.advanceTimersByTime(1);
  };
  const finish = async (): Promise<void> => void (await vi.advanceTimersByTimeAsync(2000));
  /** Every look at the clock is 3 ms later, so a chunk holds one batch. */
  const slowClock = (): void => {
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => (now += 3));
  };

  it("draws a small cached answer inside the view update, a larger one in chunks after it", async () => {
    // Two columns: the bound is in cells, so half as many rows reach it.
    for (const [rows, chunked] of [[DRAW_INLINE_CELLS / 2, false], [DRAW_INLINE_CELLS / 2 + 1, true]] as const) {
      const view = open(vi.fn().mockResolvedValue(rowsOf(rows)));
      await settle();
      await finish();
      move(view, INSIDE);
      move(view, 0);
      expect(block(view)!.querySelectorAll("thead th")).toHaveLength(2); // the header is there at once
      expect(drawn(view)).toHaveLength(chunked ? 0 : rows);
      await finish();
      expect(drawn(view)).toEqual(prefix(rows));
      expect(busy(view)).toBeNull();
    }
  });

  it("appends the rows in order, a batch to a chunk, none before a frame", async () => {
    slowClock();
    const view = open(vi.fn().mockResolvedValue(rowsOf(30)));
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    let seen = drawn(view).length;
    expect(seen).toBe(0);
    while (busy(view)) {
      chunk();
      const now = drawn(view);
      expect(now).toEqual(prefix(now.length));
      expect(now.length - seen).toBeLessThanOrEqual(CHUNK_BATCH);
      seen = now.length;
    }
    expect(seen).toBe(30);
  });

  it("moves no caret and no text while drawing, and holds the rows' room until they are all there", async () => {
    slowClock();
    const view = open(vi.fn().mockResolvedValue(rowsOf(30)));
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    const selection = view.state.selection;
    const room = () => block(view)!.querySelector<HTMLElement>(".serat-query-scroll")!.style.minHeight;
    expect(room()).not.toBe("");
    const dispatch = vi.spyOn(view, "dispatch");
    chunk();
    expect(busy(view)).toBe("true");
    await finish();
    expect(room()).toBe("");
    expect(dispatch).not.toHaveBeenCalled();
    expect(view.state.selection).toBe(selection);
    expect(view.state.doc.toString()).toBe(DOC);
  });

  it("stops a draw under way when the block's text changes or the caret enters it", async () => {
    slowClock();
    for (const interrupt of [
      (view: EditorView) => view.dispatch({ changes: { from: DOC.indexOf("title, due"), insert: "n, " } }),
      (view: EditorView) => move(view, INSIDE),
    ]) {
      const view = open(vi.fn().mockResolvedValue(rowsOf(30)));
      await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
      chunk();
      const old = block(view)!;
      const partial = old.querySelectorAll("tbody tr").length;
      expect(partial).toBeGreaterThan(0);
      expect(partial).toBeLessThan(30);
      interrupt(view);
      expect(old.isConnected).toBe(false);
      chunk();
      chunk();
      expect(old.querySelectorAll("tbody tr")).toHaveLength(partial);
    }
  });

  it("finishes the draw under way, then draws the latest answer, however fast answers come", async () => {
    let n = 0;
    const query = vi.fn(async () => rowsOf(30, `r${n++}-`));
    const view = open(query);
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    slowClock();
    const host = view.state.facet(queryHost)!;
    chunk();
    // Three more answers while the first is still being drawn: none restarts it.
    for (let i = 0; i < 3; i++) {
      host.runner.invalidate();
      await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    }
    expect(query).toHaveBeenCalledTimes(4);
    await finish();
    expect(drawn(view)).toEqual(prefix(30, "r3-"));
    expect(busy(view)).toBeNull();
  });

  it("stops a draw when the editor is destroyed", async () => {
    slowClock();
    const view = open(vi.fn().mockResolvedValue(rowsOf(30)));
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    chunk();
    const old = block(view)!;
    const partial = old.querySelectorAll("tbody tr").length;
    view.destroy();
    await finish();
    expect(old.querySelectorAll("tbody tr")).toHaveLength(partial);
    expect(partial).toBeLessThan(30);
  });

  it("holds room on the first draw of a board, a gallery and a calendar", async () => {
    for (const kind of ["board", "gallery", "calendar", "list"] as const) {
      const rows = Array.from({ length: 40 }, (_, i) => row([`t${i}`, i], { group: `g${i % 2}`, date: "2001-03-04" }));
      const view = open(vi.fn().mockResolvedValue(answer([["title", "text"], ["n", "num"]], rows, { view: { kind, grouped: kind === "board", dated: kind === "calendar" } })));
      await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
      const held = () => block(view)!.querySelector<HTMLElement>("[data-roving]")!.style.minHeight;
      expect(busy(view), kind).toBe("true");
      expect(held(), kind).toContain("calc(");
      await finish();
      expect(held(), kind).toBe("");
      view.destroy();
    }
  });

  it("keeps the old rows, and the focus, until a redraw is whole", async () => {
    let n = 0;
    const view = open(vi.fn(async () => rowsOf(30, `r${n++}-`)));
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    await finish();
    slowClock();
    const sort = () => block(view)!.querySelectorAll<HTMLButtonElement>(".serat-query-sort")[1];
    sort().focus();
    const before = drawn(view);
    sort().click();
    chunk();
    expect(drawn(view)).toEqual(before);
    expect(sort().closest("th")!.getAttribute("aria-sort")).toBeNull();
    await finish();
    expect(sort().closest("th")!.getAttribute("aria-sort")).toBe("ascending");
    expect(block(view)!.querySelectorAll("table")).toHaveLength(1);
    expect(document.activeElement).toBe(sort());
    sort().click(); // descending, then a redraw on top of it before it is done
    chunk();
    sort().click();
    await finish();
    expect(block(view)!.querySelectorAll("table")).toHaveLength(1);
    expect(drawn(view)).toHaveLength(30);
  });

  it("marks a diagnostic that arrives after the caret entered the fence", async () => {
    let refuse: (error: unknown) => void = () => undefined;
    const view = open(vi.fn(() => new Promise<QueryAnswer>((_, reject) => (refuse = reject))));
    await settle();
    move(view, INSIDE);
    expect(view.dom.querySelector(".serat-query-diagnostic")).toBeNull();
    const diagnostic = { code: "syntax-error", message: "late", byte_start: 0, byte_end: 4, span: { start: 0, end: 4 } };
    refuse({ kind: "sq_compile", diagnostics: [diagnostic] });
    await vi.advanceTimersByTimeAsync(0);
    expect(view.dom.querySelector(".serat-query-diagnostic-error")!.textContent).toBe("from");
  });

  it("stacks a narrow board: the container rules come after the rules they override", () => {
    open(vi.fn());
    // jsdom applies no container query, so the order in the mounted sheet is what is checked.
    const css = [...document.querySelectorAll("style")].map((s) => s.textContent).join("\n");
    const narrow = css.indexOf("@container (max-width: 31.99em)");
    expect(narrow).toBeGreaterThan(-1);
    for (const selector of [".serat-query-board {", ".serat-query-column {"]) {
      const base = css.indexOf(selector);
      expect(base).toBeGreaterThan(-1);
      expect(base).toBeLessThan(narrow);
      expect(css.lastIndexOf(selector)).toBeGreaterThan(narrow);
    }
  });

  it("leaves unclosed, empty and other-language fences raw", () => {
    for (const fence of ["```sq\nfrom notes", "```sq\n```", "```sql\nselect 1\n```"]) {
      expect(block(open(vi.fn(), `intro\n\n${fence}`))).toBeNull();
    }
  });

  it("marks the diagnostic's range in the raw source once the cursor enters", async () => {
    const start = SQ.indexOf("select");
    const diagnostic = { code: "syntax-error", message: "not that", byte_start: start, byte_end: start + 6, span: { start, end: start + 6 } };
    const view = open(vi.fn().mockRejectedValue({ kind: "sq_compile", diagnostics: [diagnostic] }));
    await settle();
    expect(block(view)!.textContent).toContain("not that");
    move(view, INSIDE);
    const mark = view.dom.querySelector<HTMLElement>(".serat-query-diagnostic-error")!;
    expect(mark.textContent).toBe("select");
    expect(mark.title).toBe("not that");
  });
});

describe("in CodeMirrorEditor", () => {
  afterEach(() => {
    vi.useRealTimers();
    document.body.innerHTML = "";
  });

  async function mountNote(query: QueryIpcAdapter["query"]) {
    vi.useFakeTimers();
    let changed: (() => void) | null = null;
    let status: ((s: IndexStatus) => void) | null = null;
    const none = async () => () => undefined;
    const ipc = {
      savePatch: vi.fn(),
      writeFile: vi.fn(),
      readFile: vi.fn(),
      requestExternalDiff: vi.fn(),
      rebaseBuffer: vi.fn(),
      noteOpened: vi.fn().mockResolvedValue(undefined),
      noteClosed: vi.fn().mockResolvedValue(undefined),
      flushAck: vi.fn(),
      onExternalChange: none,
      onClosingCancelled: vi.fn().mockResolvedValue(() => undefined),
      onClosing: none,
    } as unknown as EditorIpcAdapter;
    const linkIpc: LinkIpcAdapter = {
      resolveLinks: vi.fn().mockResolvedValue([{ target: "Ann", path: "people/Ann.md", subpath_found: null, via: "index" }]),
      noteAnchors: vi.fn(),
      switcherQuery: vi.fn(),
      onIndexChanged: async (handler) => {
        changed = () => handler({ vault_id: "v", generation: 1 });
        return () => undefined;
      },
    };
    const queryIpc: QueryIpcAdapter = {
      query,
      onIndexStatus: async (handler) => {
        status = handler;
        return () => undefined;
      },
    };
    const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc, queryIpc }, attachTo: document.body });
    await (wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean> }).loadNote(DOC, "q.md", "h");
    await flushPromises();
    const root = (wrapper.find(".cm-editor-host").element as HTMLElement).shadowRoot!;
    return { wrapper, root, changed: () => changed!(), status: () => status };
  }

  it("re-runs once per burst of index://changed", async () => {
    const query = vi.fn().mockResolvedValue(PROJECTS);
    const { changed } = await mountNote(query);
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    expect(query).toHaveBeenCalledExactlyOnceWith({ text: SQ, this_path: "q.md" });
    changed();
    changed();
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    expect(query).toHaveBeenCalledTimes(2);
  });

  it("opens a row's note and a cell's link; Enter on a link is not the editor's", async () => {
    const { wrapper, root } = await mountNote(vi.fn().mockResolvedValue(PROJECTS));
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    const [alpha, annie] = root.querySelectorAll<HTMLAnchorElement>(".serat-query a");
    alpha.focus();
    // Enter on a focused anchor is the platform's click; the editor's Enter binding must not see it.
    const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    alpha.dispatchEvent(enter);
    expect(enter.defaultPrevented).toBe(false);
    alpha.click();
    annie.click();
    await flushPromises();
    expect(wrapper.emitted("open-note")).toEqual([["a.md", null], ["people/Ann.md", null]]);
    expect((wrapper.vm as unknown as { getText(): string }).getText()).toBe(DOC);
  });
});

describe("tasks #414 and #415: a link in a result is read as the index reads it", () => {
  const rows = [row(["[[b|m]]"]), row(["[[a| x]]"]), row(["[[c|]]"]), row(["[[d\\|a]]"])];
  const links = answer([["title", "text"]], rows);

  it("draws the display text trimmed, no display text as the name, and drops the backslash of a \\|", () => {
    const { root, ctx } = render({ answer: links });
    expect(texts(root, "tbody:not(.serat-query-sizer) a[data-target]")).toEqual(["m", "x", "c", "a"]);
    (root.querySelectorAll("tbody:not(.serat-query-sizer) a[data-target]")[3] as HTMLElement).click();
    expect(ctx.actions.openLink).toHaveBeenCalledWith("d", "q.md");
  });

  it("sorts by the label that is drawn", () => {
    const sorted = sortRows(rows, links, { column: 0, direction: "ascending" });
    expect(sorted.map((r) => r.cells[0].value)).toEqual(["[[d\\|a]]", "[[c|]]", "[[b|m]]", "[[a| x]]"]);
  });
});
