// Task #308 (FR-STR-10, US-13, block targets): `sq` fences inside callouts render as query blocks, and `#^id`
// link targets find their block. The document is never touched (C-01, C-04).

import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { blockWidgetsExtension, toggleCalloutFoldAtCaret } from "@/editor/blockWidgets";
import { seratMarkdown } from "@/editor/markdownLanguage";
import { focusQueryResult, queryHost, type QueryHost } from "@/editor/queryBlock";
import { QUERY_SETTLE_MS, QueryRunner } from "@/editor/queryRunner";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import { blockOffsetsById } from "@/overlays/headingTarget";

const ANSWER: QueryAnswer = {
  columns: [{ name: "title", kind: "text" }],
  rows: [{ source: { path: "a.md", patchable: true }, task_id: null, group: null, date: null, cells: [{ value: "Alpha", anchor: null }] }],
  view: { kind: "table", grouped: false, dated: false },
  truncated: false,
  warnings: [],
};

const views: EditorView[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  views.splice(0).forEach((view) => view.destroy());
  document.body.innerHTML = "";
  vi.useRealTimers();
});

async function open(doc: string, answer: (args: { text: string }) => Promise<QueryAnswer> = async () => ANSWER) {
  const query = vi.fn(answer);
  const host: QueryHost = { runner: new QueryRunner({ query }), actions: { openPath: vi.fn(), openLink: vi.fn() }, getPath: () => "q.md" };
  const state = EditorState.create({ doc, selection: { anchor: doc.length }, extensions: [seratMarkdown(), queryHost.of(host), blockWidgetsExtension()] });
  ensureSyntaxTree(state, state.doc.length, 5000);
  const view = new EditorView({ state, parent: document.body });
  views.push(view);
  await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
  await flushPromises();
  return { view, query };
}

const CALLOUT = "> [!note] Title\n> before\n> ```sq\n> from a\n> select b\n> ```\n> after\n\nend";

describe("sq fences inside callouts", () => {
  it("draws the block inside the callout's box, between its text, without the prefixes", async () => {
    const { view, query } = await open(CALLOUT);
    expect(query).toHaveBeenCalledExactlyOnceWith({ text: "from a\nselect b", this_path: "q.md" });
    const body = view.dom.querySelector(".serat-callout-body")!;
    expect(body.querySelector(".serat-query table")).not.toBeNull();
    expect(body.querySelector(".serat-query-nested")).toBeNull(); // the callout's indent, no further one
    expect([body.firstChild!.textContent, body.lastChild!.textContent]).toEqual(["before", "after"]);
    expect(body.textContent).not.toContain("```");
    expect(view.state.doc.toString()).toBe(CALLOUT);
  });

  it("draws each of several, one in a list included", async () => {
    const { query } = await open("> [!note]\n> ```sq\n> from a\n> ```\n>\n> - item\n>\n>   ```sq\n>   from b\n>   ```\n\nend");
    expect(query.mock.calls.map((call) => (call as unknown as [{ text: string }])[0].text)).toEqual(["from a", "from b"]);
  });

  it("leaves a fence in a quote or callout nested in the callout as text", async () => {
    const { view, query } = await open("> [!note]\n> > [!tip]\n> > ```sq\n> > from a\n> > ```\n\nend");
    expect(query).not.toHaveBeenCalled();
    expect(view.dom.querySelector(".serat-callout-body")!.textContent).toContain("```sq");
  });

  it.each([
    ["is closed outside it", "> [!note]\n> ```sq\n> from a\n```\n\nend"],
    ["is opened outside it", "```sq\n> [!note]\n> from a\n> ```\n\nend"],
    ["runs past its end", "> [!note]\n> ```sq\nfrom a\n```\n\nend"],
  ])("does not take a fence that %s", async (_, doc) => {
    const { view } = await open(doc);
    expect(view.dom.querySelector(".serat-callout .serat-query")).toBeNull();
  });

  it("runs a collapsed callout's query only once it is expanded", async () => {
    const doc = "> [!note]- T\n> ```sq\n> from a\n> ```\n\nend";
    const { view, query } = await open(doc);
    expect(query).not.toHaveBeenCalled();
    view.dispatch({ selection: { anchor: 0 } });
    expect(toggleCalloutFoldAtCaret(view)).toBe(true);
    view.dispatch({ selection: { anchor: doc.length } });
    await vi.advanceTimersByTimeAsync(QUERY_SETTLE_MS);
    expect(query).toHaveBeenCalledTimes(1);
    expect(view.dom.querySelector(".serat-callout .serat-query table")).not.toBeNull();
  });

  it("goes into the result from the callout's source and back to the fence", async () => {
    const { view } = await open(CALLOUT);
    view.dispatch({ selection: { anchor: CALLOUT.indexOf("before") } });
    expect(focusQueryResult(view)).toBe(true);
    const result = view.dom.querySelector<HTMLElement>(".serat-callout .serat-query")!;
    expect(result.contains(document.activeElement)).toBe(true);
    document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(view.dom.querySelector(".serat-callout")).not.toBeNull();
  });
});

describe("query.focus on a collapsed callout", () => {
  it("does nothing and says so", async () => {
    const { view } = await open("> [!note]- T\n> ```sq\n> from a\n> ```\n\nend");
    view.dispatch({ selection: { anchor: 0 } });
    expect(focusQueryResult(view)).toBe(false);
    expect(view.state.selection.main.head).toBe(0);
  });
});

describe("#^id link targets", () => {
  const at = (text: string, needle: string) => text.indexOf(needle);

  it("finds a trailing id and the start of its block", () => {
    const text = "intro\n\nfirst line\nsecond ^p1\n\n- one\n- two ^li\n\n> [!note]\n> quoted ^q";
    expect(blockOffsetsById(text, "^p1")).toEqual({ caret: at(text, "second"), top: at(text, "first line") });
    expect(blockOffsetsById(text, "^li")).toEqual({ caret: at(text, "- two"), top: at(text, "- two") });
    expect(blockOffsetsById(text, "^q")).toEqual({ caret: at(text, "> quoted"), top: at(text, "> [!note]") });
  });

  it.each(["\n", "\n\n"])("takes an id on a line of its own as naming the query block before it (%j)", (gap) => {
    const text = `intro\n\n\`\`\`sq\nfrom a\n\nselect b\n\`\`\`${gap}^tbl\n\nend`;
    expect(blockOffsetsById(text, "^tbl")).toEqual({ caret: at(text, "^tbl"), top: at(text, "```sq") });
  });

  it("answers in editor offsets for a CRLF file", () => {
    expect(blockOffsetsById("a\r\n\r\nb ^x\r\n", "^x")).toEqual({ caret: 3, top: 3 });
  });

  it("ignores ids in code, in words and in frontmatter, and headings' subpaths", () => {
    const text = "---\nk: ^x\n---\n```\ny ^x\n```\n2^x\n";
    expect(blockOffsetsById(text, "^x")).toBeNull();
    expect(blockOffsetsById(text, "Heading")).toBeNull();
  });

  it.each([
    ["a list line that looks like a closing fence", "```\n- ```\n^x\n```"],
    ["a quoted line that looks like a closing fence", "```\n> ```\ny ^x\n```"],
    ["indented code", "text\n\n    y ^x"],
    ["a code span over two lines", "a `code\ny ^x` b"],
    ["the middle of a paragraph", "y ^x\nmore"],
    ["a heading, which the index gives no id", "## Title ^x"],
    ["the middle of a quote", "> y ^x\n>\n> more"],
  ])("does not take an id in %s, and finds the real one after it", (_, before) => {
    const text = `${before}\n\nreal ^x`;
    expect(blockOffsetsById(text, "^x")?.caret).toBe(text.indexOf("real ^x"));
  });

  it.each([
    ["a line that opens with a backtick span", "```a``` b"],
    ["an unclosed fence in a callout", "> [!note]\n> ```sq\n> from a"],
    ["an unclosed fence in a list item", "- ```\n  code"],
  ])("still finds ids after %s", (_, before) => {
    const text = `${before}\n\nreal ^x`;
    expect(blockOffsetsById(text, "^x")?.caret).toBe(text.indexOf("real ^x"));
  });

  it("takes a table's id, a task's, and a list item's before its nested list", () => {
    for (const [text, line] of [
      ["| a |\n|---|\n| b ^x |", "| b"],
      ["- [ ] do ^x", "- [ ]"],
      ["- top ^x\n  - sub", "- top"],
    ]) {
      expect(blockOffsetsById(text, "^x")?.caret).toBe(text.indexOf(line));
    }
  });
});

describe("Edit query inside a callout", () => {
  it("places the caret in the fence the block stands for, not another of the callout", async () => {
    const doc = "> [!note]\n> ```sq\n> from a\n> ```\n> ```sq\n> from b\n> select ownr\n> ```\n\nend";
    const span = { start: 14, end: 18 };
    const query = vi.fn(async ({ text }: { text: string }) => {
      if (text === "from a") return ANSWER;
      throw { kind: "sq_compile", diagnostics: [{ code: "unknown-field", message: "unknown field `ownr`", byte_start: 14, byte_end: 18, span }] };
    });
    const { view } = await open(doc, query);
    view.dom.querySelector<HTMLButtonElement>(".serat-callout .serat-query-edit")!.click();
    expect(view.state.selection.main.head).toBe(doc.indexOf("ownr"));
    expect(view.dom.querySelector(".serat-query-diagnostic-error")!.textContent).toBe("ownr");
  });
});
