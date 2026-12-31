// Task #291: what #288 left of docs/03-design/ui/query-block.md (FR-VIW-01, FR-STR-10, NFR-USE-01). Answers
// are fixtures: nothing here evaluates a query (C-03) and nothing touches the document (C-04).

import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { blockWidgetsExtension } from "@/editor/blockWidgets";
import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import { createEditorCommandRegistry, normaliseChord } from "@/editor/codemirrorSetup";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { focusQueryResult, queryHost, type QueryHost } from "@/editor/queryBlock";
import { QUERY_SETTLE_MS, QueryRunner } from "@/editor/queryRunner";
import { headingOffsetByName } from "@/overlays/headingTarget";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import type { QueryColumnKind } from "@/ipc/generated/QueryColumnKind";
import type { QueryRow } from "@/ipc/generated/QueryRow";
import type { QueryValue } from "@/ipc/generated/QueryValue";
import type { QueryViewKind } from "@/ipc/generated/QueryViewKind";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

const SQ = "from type:project\nselect title, due";
const DOC = `intro\n\n\`\`\`sq\n${SQ}\n\`\`\`\n\nend`;

function row(values: QueryValue[], extra: Partial<QueryRow> = {}, path = "a.md"): QueryRow {
  return { source: { path, patchable: true }, task_id: null, group: null, date: null, cells: values.map((value) => ({ value, anchor: null })), ...extra };
}

function answer(columns: Array<[string, QueryColumnKind]>, rows: QueryRow[], kind: QueryViewKind = "table", extra: Partial<QueryAnswer> = {}): QueryAnswer {
  return {
    columns: columns.map(([name, k]) => ({ name, kind: k })),
    rows,
    view: { kind, grouped: false, dated: kind === "calendar" },
    truncated: false,
    warnings: [],
    ...extra,
  };
}

const views: EditorView[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  views.splice(0).forEach((v) => v.destroy());
  document.body.innerHTML = "";
  vi.useRealTimers();
});

async function open(result: QueryAnswer | Promise<never>, options: { doc?: string; resolve?: (targets: string[]) => LinkResolution[] } = {}) {
  const resolveLinks = vi.fn(async (_from: string, targets: string[]) => (options.resolve ?? (() => []))(targets));
  const query = vi.fn(async () => result);
  const host: QueryHost = {
    runner: new QueryRunner({ query }),
    actions: { openPath: vi.fn(), openLink: vi.fn(), resolveLinks },
    getPath: () => "q.md",
    isFocusChord: (event) => event.key === "Enter" && event.shiftKey && event.ctrlKey,
  };
  const doc = options.doc ?? DOC;
  const state = EditorState.create({ doc, extensions: [seratMarkdown(), queryHost.of(host), blockWidgetsExtension()] });
  ensureSyntaxTree(state, state.doc.length, 5000);
  const view = new EditorView({ state, parent: document.body });
  views.push(view);
  view.dispatch({ selection: { anchor: 1 } });
  await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
  await vi.advanceTimersByTimeAsync(0);
  const block = () => view.dom.querySelector<HTMLElement>(".serat-query")!;
  return { view, host, block, query, resolveLinks };
}

const press = (key: string, init: KeyboardEventInit = {}) => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  document.activeElement!.dispatchEvent(event);
  return event;
};
const focused = () => document.activeElement!.textContent;
const texts = (root: Element, selector: string) => [...root.querySelectorAll(selector)].map((n) => n.textContent);
const column = (root: Element, at: number) => [...root.querySelectorAll("tbody tr")].map((tr) => tr.children[at].textContent);

describe("sorting by a header (FR-VIW-01)", () => {
  const cases: Array<[QueryColumnKind, QueryValue[], string[], string[]]> = [
    ["num", [10, null, 9, -1], ["-1", "9", "10", ""], ["10", "9", "-1", ""]],
    ["any", ["b", "10", "0x10", null, "9"], ["9", "10", "0x10", "b", ""], ["b", "0x10", "10", "9", ""]],
    // Code point order: an astral character sorts after U+FF21, unlike `<`.
    ["text", ["b", "\u{1F600}", "A", "\uFF21", null], ["A", "b", "\uFF21", "\u{1F600}", ""], ["\u{1F600}", "\uFF21", "b", "A", ""]],
    ["date", ["2026-03-04T09:00", null, "2026-03-04", "2025-12-31"], ["2025-12-31", "2026-03-04", "2026-03-04T09:00", ""], ["2026-03-04T09:00", "2026-03-04", "2025-12-31", ""]],
    ["bool", [true, null, false], ["\u2717false", "\u2713true", ""], ["\u2713true", "\u2717false", ""]],
    ["text", ["[[z|Alpha]]", "beta"], ["Alpha", "beta"], ["beta", "Alpha"]],
  ];

  it.each(cases)("%s ascends, descends and returns to the query's order, missing last", async (kind, values, up, down) => {
    const { block } = await open(answer([["title", "text"], ["v", kind]], values.map((value, i) => row([`r${i}`, value]))));
    const original = column(block(), 1);
    const button = () => block().querySelectorAll<HTMLButtonElement>(".serat-query-sort")[1];
    const sorted = () => block().querySelector("th[aria-sort]")?.getAttribute("aria-sort") ?? null;
    const status = () => block().querySelector("[role=status]")!.textContent;
    button().click();
    expect([column(block(), 1), sorted(), status()]).toEqual([up, "ascending", "Sorted by v, ascending."]);
    button().click();
    expect([column(block(), 1), sorted(), status()]).toEqual([down, "descending", "Sorted by v, descending."]);
    button().click();
    expect([column(block(), 1), sorted(), status()]).toEqual([original, null, `Query result: ${values.length} rows.`]);
  });

  it("keeps ties in query order, sorts within groups, leaves lists unsortable and says only shown rows are sorted", async () => {
    const rows = [row(["a", 2, null], { group: "x" }), row(["b", 1, null], { group: "x" }), row(["c", 2, null], { group: "y" }), row(["d", 1, null], { group: "y" })];
    const grouped = answer([["title", "text"], ["n", "num"], ["who", "list"]], rows, "table", { truncated: true });
    grouped.view.grouped = true;
    const { block, view, query } = await open(grouped);
    expect(block().querySelectorAll(".serat-query-sort")).toHaveLength(2);
    block().querySelectorAll<HTMLButtonElement>(".serat-query-sort")[1].click();
    const names = () => texts(block(), "tbody tr td:first-child");
    expect(names()).toEqual(["b", "a", "d", "c"]);
    expect(block().textContent).toContain("Showing the first 4 of at least 5 rows, sorted among those shown. Add sort to the query to sort them all.");
    // The sort survives the caret entering and leaving, and nothing is written or asked again.
    view.dispatch({ selection: { anchor: DOC.indexOf("select") } });
    view.dispatch({ selection: { anchor: 0 } });
    expect(names()).toEqual(["b", "a", "d", "c"]);
    expect(view.state.doc.toString()).toBe(DOC);
    expect(query).toHaveBeenCalledTimes(1);
  });
});

describe("keyboard (NFR-USE-01)", () => {
  const TWO = answer([["title", "text"], ["n", "num"], ["who", "list"]], [row(["Alpha", 2, ["[[Ann]]", "[[Bo]]"]]), row(["Beta", 1, null], {}, "b.md")]);

  it("is a grid with one tab stop, moved by arrows, Home and End", async () => {
    const { view, block } = await open(TWO);
    expect(block().querySelector("table")!.getAttribute("role")).toBe("grid");
    const stops = () => [...block().querySelectorAll<HTMLElement>("[tabindex='0']")];
    expect(stops()).toHaveLength(1);
    expect([...block().querySelectorAll<HTMLElement>("a, button")].every((n) => n.tabIndex === -1 || n === stops()[0])).toBe(true);
    expect(focusQueryResult(view)).toBe(true);
    expect(focused()).toBe("title");
    press("ArrowDown");
    expect(focused()).toBe("Alpha");
    press("ArrowRight");
    expect(focused()).toBe("2");
    press("ArrowDown");
    press("ArrowDown"); // the edge
    expect(focused()).toBe("1");
    press("End");
    expect(focused()).toBe("");
    press("Home", { ctrlKey: true });
    expect(focused()).toBe("title");
    expect(stops()).toHaveLength(1);
  });

  it("opens a cell's one link, steps among several, and Escape backs out", async () => {
    const { view, block, host } = await open(TWO);
    focusQueryResult(view);
    press("ArrowDown");
    press("Enter");
    expect(host.actions.openPath).toHaveBeenCalledWith("a.md");
    press("End");
    press("Enter");
    expect(focused()).toBe("Ann");
    press("ArrowRight");
    expect(focused()).toBe("Bo");
    press("Escape");
    expect(focused()).toBe("Ann, Bo");
    press("Escape");
    expect(view.hasFocus).toBe(true);
    expect(block()).not.toBeNull();
  });

  it("keeps the row and column across a sort made from the keyboard", async () => {
    const { view, block } = await open(TWO);
    focusQueryResult(view);
    press("ArrowRight");
    expect(press("Enter").defaultPrevented).toBe(false); // the button's own click
    (document.activeElement as HTMLButtonElement).click();
    expect(document.activeElement).toBe(block().querySelectorAll(".serat-query-sort")[1]);
  });

  it("puts the caret in the source with the focus chord, and goes back into the result", async () => {
    const { view, block } = await open(TWO);
    focusQueryResult(view);
    press("Enter", { ctrlKey: true, shiftKey: true });
    expect(view.state.selection.main.head).toBe(DOC.indexOf("from"));
    expect(block()).toBeNull();
    expect(focusQueryResult(view)).toBe(true);
    expect(block().contains(document.activeElement)).toBe(true);
    expect(view.state.doc.toString()).toBe(DOC);
  });

  it("moves between board columns and cards, and between gallery cards by the grid's width", async () => {
    const rows = [row(["A"], { group: "x" }), row(["B"], { group: "x" }), row(["C"], { group: "y" })];
    const board = answer([["title", "text"]], rows, "board");
    board.view.grouped = true;
    const first = await open(board);
    focusQueryResult(first.view);
    press("ArrowDown");
    expect(focused()).toBe("B");
    press("ArrowRight"); // the shorter column has nothing on this line
    expect(focused()).toBe("B");
    press("ArrowUp");
    press("ArrowRight");
    expect(focused()).toBe("C");
    first.view.destroy();
    document.body.innerHTML = "";

    const offsetTop = vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
      return this.parentElement ? Math.floor([...this.parentElement.children].indexOf(this) / 2) * 100 : 0;
    });
    const second = await open(answer([["title", "text"]], [row(["A"]), row(["B"]), row(["C"])], "gallery"));
    focusQueryResult(second.view);
    press("ArrowRight");
    press("ArrowDown"); // the last line is short: its last card
    expect(focused()).toBe("CC");
    offsetTop.mockRestore();
  });

  it("has a query.focus command whose chord no other command holds", () => {
    const noop = () => true;
    for (const platform of ["mac", "win", "linux"] as const) {
      const registry = createEditorCommandRegistry({ save: noop, toggleLivePreview: noop, followLink: noop, focusQuery: noop }, platform);
      const command = registry.get("query.focus")!;
      expect([command.name, command.defaultBinding]).toEqual(["Focus query result", "Mod-Shift-Enter"]);
      const chord = normaliseChord("Mod-Shift-Enter", platform);
      expect(registry.list().filter((c) => c.defaultBinding && normaliseChord(c.defaultBinding, platform) === chord)).toHaveLength(1);
      expect(() => registry.buildKeymap()).not.toThrow();
    }
  });
});

describe("calendar", () => {
  const rows = [1, 2, 3, 4, 5].map((n) => row([`t${n}`], { date: "2001-03-04" }));
  const CAL = answer([["title", "text"]], [...rows, row(["later"], { date: "2001-05-01" }), row(["early"], { date: "2001-03-20" })], "calendar");

  it("shows three rows of a day until asked, and keeps the month and the day across caret moves", async () => {
    vi.setSystemTime(new Date(2001, 2, 1));
    const { view, block } = await open(CAL);
    const day = () => block().querySelector("td[data-date='2001-03-04']")!;
    const more = () => day().querySelector<HTMLButtonElement>(".serat-query-more")!;
    expect(day().querySelectorAll("li")).toHaveLength(3);
    expect(more().textContent).toBe("+2 more");
    more().click();
    expect(day().querySelectorAll("li")).toHaveLength(5);
    expect(more().textContent).toBe("Show fewer");
    block().querySelectorAll<HTMLButtonElement>(".serat-query-nav button")[1].click();
    expect(block().querySelector("caption")!.textContent).toBe("May 2001");
    view.dispatch({ selection: { anchor: DOC.indexOf("select") } });
    view.dispatch({ selection: { anchor: 0 } });
    expect(block().querySelector("caption")!.textContent).toBe("May 2001");
    block().querySelector<HTMLButtonElement>(".serat-query-nav button")!.click();
    expect(day().querySelectorAll("li")).toHaveLength(5);
  });

  it("starts the tab stop on a day with rows and moves by day and week, naming days in full", async () => {
    vi.setSystemTime(new Date(2001, 2, 1));
    const { view, block } = await open(CAL);
    expect(block().querySelector("table")!.getAttribute("role")).toBe("grid");
    focusQueryResult(view);
    const at = () => (document.activeElement as HTMLElement).dataset.date;
    expect(at()).toBe("2001-03-04");
    expect(document.activeElement!.querySelector(".serat-query-day-full")!.textContent).toBe("4 March 2001");
    press("ArrowDown");
    expect(at()).toBe("2001-03-11");
    press("ArrowRight");
    expect(at()).toBe("2001-03-11"); // Sunday is the end of the row in a Monday-first week
  });

  it("has a narrow agenda: only days with rows, under their full date", async () => {
    await open(CAL);
    const css = [...document.querySelectorAll("style")].map((s) => s.textContent).join("\n");
    const narrow = css.slice(css.indexOf("@container (max-width: 31.99em)"));
    expect(narrow).toContain("td:not(:has(ul))");
    expect(narrow).toContain(".serat-query-day-full");
  });
});

describe("unresolved links and gallery covers", () => {
  const resolve = (targets: string[]): LinkResolution[] =>
    targets.map((target) => ({
      target,
      path: target === "gone" ? null : target.endsWith(".png") ? `assets/${target}` : `${target}.md`,
      subpath_found: null,
      via: "index",
    }));

  it("styles a link that resolves to nothing, and only that one", async () => {
    const { block, resolveLinks } = await open(answer([["title", "text"], ["who", "list"]], [row(["t", ["[[gone]]", "[[Ann]]", "[[gone]]"]])]), { resolve });
    expect(resolveLinks).toHaveBeenCalledExactlyOnceWith("q.md", ["gone", "Ann"]);
    expect(texts(block(), "a.serat-query-unresolved")).toEqual(["gone", "gone"]);
  });

  it("asks in batches of at most 1,000 targets", async () => {
    const many = Array.from({ length: 1001 }, (_, i) => `[[n${i}]]`);
    const { resolveLinks } = await open(answer([["title", "text"], ["who", "list"]], [row(["t", many])]), { resolve });
    expect(resolveLinks.mock.calls.map(([, targets]) => targets.length)).toEqual([1000, 1]);
  });

  it("covers a card with its first image link, else its own image, else its title", async () => {
    const rows = [row(["linked", ["[[note]]", "[[pic.png]]"]]), row(["own", null], {}, "dir/scan.jpg"), row(["plain", null])];
    const { block } = await open(answer([["title", "text"], ["files", "list"]], rows, "gallery"), { resolve });
    const covers = [...block().querySelectorAll<HTMLElement>(".serat-query-cover")];
    expect(covers.map((c) => c.querySelector("img")?.getAttribute("src") ?? c.textContent)).toEqual([
      "serat-asset://localhost/assets/pic.png",
      "serat-asset://localhost/dir/scan.jpg",
      "plain",
    ]);
    const img = covers[0].querySelector("img")!;
    expect([img.getAttribute("alt"), img.loading]).toEqual(["", "lazy"]);
    img.dispatchEvent(new Event("error")); // online-only or gone: the asset scheme answers 404
    expect(covers[0].textContent).toBe("linked");
  });
});

describe("a gallery cover on a re-resolve of an unchanged result", () => {
  const CARD = answer([["title", "text"], ["files", "list"]], [row(["linked", ["[[pic]]"]])], "gallery");

  async function covered() {
    let path: string | null = "assets/pic.png";
    const opened = await open(CARD, { resolve: (targets) => targets.map((target) => ({ target, path, subpath_found: null, via: "index" })) });
    const cover = opened.block().querySelector<HTMLElement>(".serat-query-cover")!;
    const resolveAs = async (next: string | null) => {
      path = next;
      opened.host.runner.invalidate();
      await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    };
    expect(cover.querySelector("img")).not.toBeNull();
    return { cover, resolveAs };
  }

  it("falls back to the title when a new cover fails to load", async () => {
    const { cover, resolveAs } = await covered();
    await resolveAs("assets/new.png");
    const img = cover.querySelector("img")!;
    expect(img.getAttribute("src")).toContain("new.png");
    img.dispatchEvent(new Event("error"));
    expect([cover.querySelector("img"), cover.textContent]).toEqual([null, "linked"]);
  });

  it("drops the cover of a link that became unresolved, and takes it back", async () => {
    const { cover, resolveAs } = await covered();
    await resolveAs(null);
    expect([cover.querySelector("img"), cover.textContent]).toEqual([null, "linked"]);
    await resolveAs("assets/pic.png");
    expect(cover.querySelector("img")).not.toBeNull();
  });
});

describe("query.focus where no result can be drawn", () => {
  it.each([
    ["live preview is off", DOC, false],
    ["the fence is the whole note", `\`\`\`sq\n${SQ}\n\`\`\``, true],
  ])("does nothing and says so when %s", (_, doc, rendered) => {
    const host: QueryHost = { runner: new QueryRunner({ query: vi.fn() }), actions: { openPath: vi.fn(), openLink: vi.fn() }, getPath: () => "q.md" };
    const extensions = [seratMarkdown(), queryHost.of(host), rendered ? blockWidgetsExtension() : []];
    const state = EditorState.create({ doc, selection: { anchor: doc.indexOf("select") }, extensions });
    ensureSyntaxTree(state, state.doc.length, 5000);
    const view = new EditorView({ state, parent: document.body });
    views.push(view);
    expect(focusQueryResult(view)).toBe(false);
    expect(view.state.selection.main.head).toBe(doc.indexOf("select"));
  });
});

describe("sq fences inside lists and quotes", () => {
  it.each([
    ["a quote", "x\n\n> ```sq\n> from a\n> select b\n> ```\n\nend", "from a\nselect b"],
    ["a list item", "- item\n\n  ```sq\n  from a\n    select b\n  ```\n\nend", "from a\n  select b"],
    ["a list in a quote", "x\n\n> - ```sq\n>   from a\n>   ```\n\nend", "from a"],
  ])("renders and runs the statement in %s without its prefix", async (_, doc, statement) => {
    const { view, block, query } = await open(answer([["title", "text"]], [row(["A"])]), { doc });
    expect(query).toHaveBeenCalledExactlyOnceWith({ text: statement, this_path: "q.md" });
    expect(block().querySelector("table")).not.toBeNull();
    view.dispatch({ selection: { anchor: doc.indexOf("from a") } });
    expect(view.dom.querySelector(".serat-query")).toBeNull();
    expect(view.state.doc.toString()).toBe(doc);
  });

  it("marks a diagnostic and places Edit query on the right line of a quoted fence", async () => {
    const doc = "x\n\n> ```sq\n> from a\n> select ownr\n> ```\n\nend";
    const span = { start: 14, end: 18 };
    const rejected = Promise.reject({ kind: "sq_compile", diagnostics: [{ code: "unknown-field", message: "unknown field `ownr`", byte_start: 14, byte_end: 18, span }] });
    rejected.catch(() => {});
    const { view, block } = await open(rejected, { doc });
    expect(block().textContent).toContain("Line 2, column 8");
    expect(block().querySelector(".serat-query-excerpt")!.textContent).toBe("select ownr");
    expect(block().querySelector(".serat-query-underline")!.textContent).toBe("ownr");
    block().querySelector<HTMLButtonElement>(".serat-query-edit")!.click();
    expect(view.state.selection.main.head).toBe(doc.indexOf("ownr"));
    expect(view.dom.querySelector(".serat-query-diagnostic-error")!.textContent).toBe("ownr");
  });

  it("underlines a blank for an error at the end of the input", async () => {
    const at = SQ.length;
    const rejected = Promise.reject({ kind: "sq_compile", diagnostics: [{ code: "syntax-error", message: "more", byte_start: at, byte_end: at, span: { start: at, end: at } }] });
    rejected.catch(() => {});
    const { block } = await open(rejected);
    expect(block().querySelector(".serat-query-underline")!.textContent).toBe(" ");
    expect(block().textContent).toContain(`Line 2, column ${"select title, due".length + 1}`);
  });
});

describe("#heading link targets", () => {
  it("finds the heading a link names, outside frontmatter and code", () => {
    const text = "---\n# not: this\n---\n```\n# Risks\n```\n## Plan\n## **Open** risks\nbody";
    expect(headingOffsetByName(text, "open risks")).toBe(text.indexOf("## **Open**"));
    expect(headingOffsetByName(text, "Plan#Open risks")).toBe(text.indexOf("## **Open**"));
    expect(headingOffsetByName(text, "Risks")).toBeNull();
    expect(headingOffsetByName(text, "^abc")).toBeNull();
  });

  it("hands the host the heading of the link it activated", async () => {
    const ipc = {
      noteOpened: vi.fn().mockResolvedValue(undefined),
      noteClosed: vi.fn(),
      onExternalChange: async () => () => undefined,
      onClosingCancelled: vi.fn().mockResolvedValue(() => undefined),
      onClosing: async () => () => undefined,
    } as unknown as EditorIpcAdapter;
    const linkIpc = {
      resolveLinks: async () => [{ target: "Plan#Open risks", path: "Plan.md", subpath_found: true, via: "index" }],
      onIndexChanged: async () => () => undefined,
    } as unknown as LinkIpcAdapter;
    const queryIpc = { query: async () => answer([["title", "text"], ["see", "text"]], [row(["t", "[[Plan#Open risks]]"])]), onIndexStatus: async () => () => undefined };
    const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc, queryIpc }, attachTo: document.body });
    await (wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean> }).loadNote(DOC, "q.md", "h");
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    const root = (wrapper.find(".cm-editor-host").element as HTMLElement).shadowRoot!;
    root.querySelector<HTMLAnchorElement>("a[data-target]")!.click();
    await flushPromises();
    expect(wrapper.emitted("open-note")).toEqual([["Plan.md", "Open risks"]]);
    // The registry's binding, pressed inside the result, goes back to the source.
    const link = root.querySelector<HTMLAnchorElement>("a[data-target]")!;
    link.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    expect(root.querySelector(".serat-query")).toBeNull();
    wrapper.unmount();
  });
});
