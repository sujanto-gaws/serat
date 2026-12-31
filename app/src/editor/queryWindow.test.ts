// Task #319: the windowed body of a long query table (NFR-PRF-02, FR-STR-10, US-13, FR-VIW-01, NFR-USE-01).
// jsdom lays nothing out, so the window takes its guesses: 23px rows, 18 in view, 6 beyond.

import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { blockWidgetsExtension } from "@/editor/blockWidgets";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { queryHost, type QueryHost, QueryWidget } from "@/editor/queryBlock";
import { CHUNK_BATCH } from "@/editor/queryDraw";
import { QUERY_SETTLE_MS, QueryRunner } from "@/editor/queryRunner";
import { WINDOW_AFTER_LINES } from "@/editor/queryWindow";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import type { QueryValue } from "@/ipc/generated/QueryValue";
import { PARSE_DEADLINE_MS } from "@/test/parse";

const DOC = "intro\n\n```sq\nfrom type:project\nselect title, n, who\n```\n\nend";
const ROW = 23;

function answer(count: number, grouped = false): QueryAnswer {
  return {
    columns: [{ name: "title", kind: "text" }, { name: "n", kind: "num" }, { name: "who", kind: "text" }],
    rows: Array.from({ length: count }, (_, i) => ({
      source: { path: `n/${i}.md`, patchable: true },
      task_id: null,
      group: grouped ? (i < count / 2 ? "open" : "done") : null,
      date: null,
      cells: ([`t${i}`, i, i === 200 ? "[[A much longer name than the others]]" : `[[P${i % 3}]]`] as QueryValue[]).map((value) => ({ value, anchor: null })),
    })),
    view: { kind: "table", grouped, dated: false },
    truncated: false,
    warnings: [],
  };
}

const views: EditorView[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  views.splice(0).forEach((v) => v.destroy());
  document.body.innerHTML = "";
  vi.useRealTimers();
});

async function open(result: QueryAnswer | Promise<QueryAnswer>) {
  const resolveLinks = vi.fn(async (_from: string, targets: string[]) => targets.map((target) => ({ target, path: target === "P1" ? null : `${target}.md` }) as LinkResolution));
  const query = vi.fn(async () => result);
  const host: QueryHost = { runner: new QueryRunner({ query }), actions: { openPath: vi.fn(), openLink: vi.fn(), resolveLinks }, getPath: () => "q.md" };
  const state = EditorState.create({ doc: DOC, extensions: [seratMarkdown(), queryHost.of(host), blockWidgetsExtension()] });
  ensureSyntaxTree(state, state.doc.length, 5000);
  const view = new EditorView({ state, parent: document.body });
  views.push(view);
  view.dispatch({ selection: { anchor: 1 } });
  await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
  await vi.advanceTimersByTimeAsync(2000);
  const block = () => view.dom.querySelector<HTMLElement>(".serat-query")!;
  const wrap = () => block().querySelector<HTMLElement>(".serat-query-windowed")!;
  const rows = () => [...block().querySelectorAll<HTMLTableRowElement>("tbody tr[data-line]")];
  const lines = () => rows().map((tr) => Number(tr.dataset.line));
  const scroll = async (top: number) => {
    wrap().scrollTop = top;
    wrap().dispatchEvent(new Event("scroll"));
    await vi.advanceTimersByTimeAsync(50);
  };
  return { view, host, block, wrap, rows, lines, scroll, resolveLinks, query };
}

const press = (key: string, init: KeyboardEventInit = {}) => document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }));
const range = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => from + i);
/** The room the body takes, drawn rows and spacers, in rows. */
const room = (block: HTMLElement) =>
  [...block.querySelectorAll<HTMLTableRowElement>("tbody:not(.serat-query-sizer) tr")].reduce((sum, tr) => sum + (tr.dataset.line !== undefined ? 1 : Number.parseInt(tr.cells[0].style.height) / ROW), 0);
const tabStops = (block: HTMLElement) => block.querySelectorAll("[tabindex='0']");
const tabbable = (block: HTMLElement) => [...block.querySelectorAll<HTMLElement>("a, button")].filter((n) => n.tabIndex >= 0 && n.getAttribute("tabindex") !== "0");

describe("a long query table", () => {
  it("is windowed only past the bound", async () => {
    const { block } = await open(answer(WINDOW_AFTER_LINES));
    expect(block().querySelector(".serat-query-windowed")).toBeNull();
    expect(block().querySelectorAll("tbody tr")).toHaveLength(WINDOW_AFTER_LINES);
    expect(block().querySelector("table")!.hasAttribute("aria-rowcount")).toBe(false);
  });

  it("draws the lines in view and a few more, holds the room of the rest and says where each row is", async () => {
    const { block, lines, rows } = await open(answer(500));
    expect(lines()).toEqual(range(0, 25));
    expect(room(block())).toBe(500);
    expect(block().querySelector("table")!.getAttribute("aria-rowcount")).toBe("501");
    expect(block().querySelector("thead tr")!.getAttribute("aria-rowindex")).toBe("1");
    expect(rows()[0].getAttribute("aria-rowindex")).toBe("2");
    expect([...block().querySelectorAll(".serat-query-spacer")].every((tr) => tr.getAttribute("aria-hidden") === "true")).toBe(true);
    expect(block().querySelector("[aria-live=polite]")!.textContent).toBe("Query result: 500 rows.");
    // The widest text of each column sizes it, drawn or not, and nothing reads the row that does so.
    const sizer = block().querySelector(".serat-query-sizer")!;
    expect(sizer.getAttribute("aria-hidden")).toBe("true");
    expect([...sizer.querySelectorAll("td")].map((td) => td.textContent)).toEqual(["t100", "100", "A much longer name than the others"]);
  });

  it("fills the window in chunks, never the whole of it before the first frame", async () => {
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => (now += 3));
    const resolve: { now?: (value: QueryAnswer) => void } = {};
    const { rows } = await open(new Promise<QueryAnswer>((done) => (resolve.now = done)));
    resolve.now!(answer(500));
    await vi.advanceTimersByTimeAsync(0);
    expect(rows()).toHaveLength(0);
    vi.advanceTimersToNextFrame();
    expect(rows()).toHaveLength(0);
    vi.advanceTimersByTime(1);
    expect(rows()).toHaveLength(CHUNK_BATCH);
    vi.restoreAllMocks();
    await vi.advanceTimersByTimeAsync(2000);
    expect(rows()).toHaveLength(25);
  });

  it("follows the scroll position once per frame, and keeps it when the caret passes through", async () => {
    const { block, view, wrap, lines, scroll } = await open(answer(500));
    wrap().scrollTop = 100 * ROW;
    wrap().dispatchEvent(new Event("scroll"));
    expect(lines()[0]).toBe(0); // nothing in the scroll handler itself
    await vi.advanceTimersByTimeAsync(50);
    expect(lines()).toEqual(range(94, 125));
    expect(room(block())).toBe(500);
    await scroll(10_000 * ROW);
    expect(lines()).toEqual(range(476, 500));
    await scroll(100 * ROW);
    view.dispatch({ selection: { anchor: DOC.indexOf("select") } });
    view.dispatch({ selection: { anchor: 0 } });
    await vi.advanceTimersByTimeAsync(2000);
    expect(lines()).toEqual(range(94, 125));
    expect(wrap().scrollTop).toBe(100 * ROW);
  });

  it("moves the focus over rows not drawn, with one tab stop", async () => {
    // It waits on nothing: the timers are fake and each key press is handled before `press` returns. Its cost is
    // the presses, over a second of processor time, which on a loaded machine passed Vitest's 5 s (#377). Most
    // of it is fixed per press; walking the rows of the answer is about a third at 101 rows. So the limit below
    // only bounds a hang. 101 rows are still windowed, and row 40 is past what is drawn at first.
    const { block, lines } = await open(answer(101));
    expect(lines()).not.toContain(40);
    block().querySelector<HTMLElement>("tbody tr[data-line] td")!.focus();
    for (let i = 0; i < 40; i++) press("ArrowDown");
    expect(document.activeElement!.textContent).toBe("t40");
    expect(lines()).toContain(40);
    expect(tabStops(block())).toHaveLength(1);
    expect(tabbable(block())).toEqual([]);
    press("End", { ctrlKey: true });
    expect(document.activeElement!.textContent).toBe("P1"); // the last row's last cell
    expect(document.activeElement!.closest("tr")!.dataset.line).toBe("100");
    press("Home", { ctrlKey: true });
    expect(document.activeElement!.closest("thead")).not.toBeNull();
    press("ArrowDown");
    expect(document.activeElement!.textContent).toBe("t0");
    expect(tabStops(block())).toHaveLength(1);
  }, PARSE_DEADLINE_MS);

  it("keeps the focused row, the same node, while the reader scrolls away from it", async () => {
    const { block, lines, scroll } = await open(answer(500));
    const cell = block().querySelector<HTMLElement>("tbody tr[data-line='3'] td")!;
    cell.focus();
    await scroll(300 * ROW);
    expect(document.activeElement).toBe(cell);
    expect(lines()).toEqual([3, ...range(294, 325)]);
    expect(room(block())).toBe(500);
    press("ArrowDown");
    expect(document.activeElement!.textContent).toBe("t4");
    expect(lines()).not.toContain(300);
  });

  it("sorts every row, drawn or not, and keeps the focus where it was", async () => {
    const { block, rows } = await open(answer(500));
    const button = () => block().querySelectorAll<HTMLButtonElement>(".serat-query-sort")[1];
    for (let i = 0; i < 2; i++) {
      button().focus();
      button().click(); // ascending, then descending
      await vi.advanceTimersByTimeAsync(2000);
    }
    expect(rows()[0].cells[0].textContent).toBe("t499");
    expect(document.activeElement).toBe(button());
    expect(block().querySelectorAll("table")).toHaveLength(1);
    // A focused row keeps its place, not its content, as in a short table.
    press("ArrowDown");
    expect(document.activeElement!.textContent).toBe("499");
  });

  it("counts group headings as lines and labels each body", async () => {
    const { block, lines, scroll } = await open(answer(100, true));
    expect([...block().querySelectorAll("tbody[aria-label]")].map((b) => b.getAttribute("aria-label"))).toEqual(["open (50)", "done (50)"]);
    expect(room(block())).toBe(102);
    await scroll(50 * ROW);
    expect(lines()).toContain(51);
    expect(block().querySelector("tbody tr[data-line='51']")!.textContent).toBe("done (50)");
    block().querySelector<HTMLElement>("tbody tr[data-line='50'] td")!.focus();
    press("ArrowDown"); // onto the heading, which spans
    expect(document.activeElement!.textContent).toBe("done (50)");
    press("ArrowDown");
    expect(document.activeElement!.textContent).toBe("t50");
  });

  it("styles the unresolved links of rows drawn later, asking nothing more", async () => {
    const { block, scroll, resolveLinks } = await open(answer(500));
    const calls = resolveLinks.mock.calls.length;
    await scroll(300 * ROW);
    const found = [...block().querySelectorAll<HTMLAnchorElement>("tbody tr[data-line] a[data-target='P1']")];
    expect(found.length).toBeGreaterThan(0);
    expect(found.every((a) => a.classList.contains("serat-query-unresolved"))).toBe(true);
    expect(resolveLinks.mock.calls.length).toBe(calls);
  });

  it("keeps a press on its box, where the scrollbar is, from the editor", async () => {
    const { host, wrap } = await open(answer(500));
    const press = new MouseEvent("mousedown");
    Object.defineProperty(press, "target", { value: wrap() });
    expect(new QueryWidget(host, "", null).ignoreEvent(press)).toBe(true);
  });

  it("says how many rows there are, unless the result was cut and already says it", async () => {
    const notes = (block: HTMLElement) => [...block.querySelectorAll(".serat-query-note")].map((n) => n.textContent);
    const whole = await open(answer(500));
    expect(notes(whole.block())).toEqual(["500 rows"]);
    expect(whole.wrap().nextElementSibling!.textContent).toBe("500 rows");
    const cut = await open({ ...answer(500), truncated: true });
    expect(notes(cut.block())).toHaveLength(1);
    expect(notes(cut.block())[0]).toContain("Showing the first 500");
    expect(notes((await open(answer(3))).block())).toEqual([]);
  });

  /** jsdom lays nothing out: says which contents are wider than their box. */
  const widths = (cut: (content: HTMLElement) => boolean) => {
    vi.spyOn(HTMLElement.prototype, "scrollWidth", "get").mockImplementation(function (this: HTMLElement) {
      return this.classList.contains("serat-query-cut") && cut(this) ? 900 : 0;
    });
  };

  it("cuts body cells and the column-width row alike, and gives only a cut cell a title", async () => {
    const { block } = await open(answer(500));
    widths((content) => content.textContent === "t0");
    expect([...block().querySelectorAll("tbody td")].filter((td) => !td.parentElement!.matches(".serat-query-spacer")).every((td) => td.firstElementChild!.classList.contains("serat-query-cut"))).toBe(true);
    const [first, second] = block().querySelectorAll<HTMLElement>("tbody tr[data-line] td:first-child");
    for (const td of [first, second]) td.querySelector("a")!.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    expect(first.title).toBe("t0");
    expect(second.hasAttribute("title")).toBe(false);
  });

  it("shows a focused cut cell in full, until Escape, a move or a scroll", async () => {
    const { view, block, scroll } = await open(answer(500));
    widths((content) => content.closest("td")!.cellIndex === 0);
    const boxes = () => [...block().querySelectorAll(".serat-query-full")];
    const focus = async (line: number) => {
      block().querySelector<HTMLElement>(`tbody tr[data-line='${line}'] td`)!.focus();
      await vi.advanceTimersByTimeAsync(50);
    };
    await focus(1);
    expect(boxes().map((box) => [box.textContent, box.getAttribute("aria-hidden")])).toEqual([["t1", "true"]]);
    press("Escape"); // shuts the box only
    expect(boxes()).toHaveLength(0);
    expect(document.activeElement!.textContent).toBe("t1");
    press("Escape"); // leaves the result
    expect(document.activeElement).toBe(view.contentDOM);
    await focus(2);
    press("ArrowRight"); // a cell that is not cut
    await vi.advanceTimersByTimeAsync(50);
    expect(boxes()).toHaveLength(0);
    await focus(3);
    expect(boxes()).toHaveLength(1);
    await scroll(10 * ROW);
    expect(boxes()).toHaveLength(0);
  });

  it("fills the window at the next frame when scrolled during a chunked draw, with no gap", async () => {
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => (now += 3));
    const resolve: { now?: (value: QueryAnswer) => void } = {};
    const { block, rows, lines, wrap } = await open(new Promise<QueryAnswer>((done) => (resolve.now = done)));
    resolve.now!(answer(500));
    await vi.advanceTimersByTimeAsync(0);
    vi.advanceTimersToNextFrame();
    vi.advanceTimersByTime(1);
    expect(rows()).toHaveLength(CHUNK_BATCH);
    wrap().scrollTop = 100 * ROW;
    wrap().dispatchEvent(new Event("scroll"));
    vi.advanceTimersToNextFrame();
    expect(lines()).toEqual(range(94, 125));
    expect(room(block())).toBe(500);
    vi.restoreAllMocks();
    await vi.advanceTimersByTimeAsync(2000);
    expect(lines()).toEqual(range(94, 125));
    expect(wrap().scrollTop).toBe(100 * ROW);
  });

  it("does not undo a scroll made in the frame after a redraw", async () => {
    const { block, wrap, lines, scroll } = await open(answer(500));
    await scroll(100 * ROW);
    block().querySelectorAll<HTMLButtonElement>(".serat-query-sort")[1].click();
    // To the swap of the redrawn table, and no further.
    const first = wrap();
    while (wrap() === first) vi.advanceTimersToNextTimer();
    wrap().scrollTop = 110 * ROW;
    wrap().dispatchEvent(new Event("scroll"));
    await vi.advanceTimersByTimeAsync(100);
    expect(wrap().scrollTop).toBe(110 * ROW);
    expect(lines()).toContain(110);
  });

  it("reads the box once, and takes the row height again when the text size changes", async () => {
    const observers: Array<() => void> = [];
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: () => void) {
          observers.push(callback);
        }
        observe(): void {}
        unobserve(): void {}
        disconnect(): void {}
      },
    );
    const size = { row: 23, box: 432 };
    const heights = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
      return this.tagName === "THEAD" || this.tagName === "TR" ? size.row : 0;
    });
    let reads = 0;
    const boxes = vi.spyOn(Element.prototype, "clientHeight", "get").mockImplementation(function (this: Element) {
      if (!this.classList.contains("serat-query-windowed")) return 0;
      reads++;
      return size.box;
    });
    const { block, scroll } = await open(answer(500));
    const height = () => block().querySelector("table")!.style.getPropertyValue("--query-row");
    observers.at(-1)!();
    expect(height()).toBe("23px");
    reads = 0;
    await scroll(50 * ROW);
    expect(reads).toBe(0);
    size.row = 30;
    observers.at(-1)!();
    expect(height()).toBe("30px");
    // The same row is still at the top of what is in view, and the window is around it.
    expect(block().querySelector<HTMLElement>(".serat-query-windowed")!.scrollTop).toBe(50 * 30);
    expect(block().querySelector("tbody tr[data-line='50']")).not.toBeNull();
    expect(block().querySelector("tbody tr[data-line]")!.getAttribute("data-line")).toBe("44");
    expect(room(block()) * ROW).toBeGreaterThan(500 * ROW);
    vi.unstubAllGlobals();
    heights.mockRestore();
    boxes.mockRestore();
  });
});
