// What a drawn table cell and callout show of inline Markdown (task #448; FR-EDT-02 v1.33; T-09).

import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

const linkIpc = {
  resolveLinks: vi.fn(async ({ targets }: { targets: string[] }) =>
    targets.map((target) => ({ target, path: "notes/Alpha.md", subpath_found: null, via: "index" as const })),
  ),
  onIndexChanged: async () => () => undefined,
  noteAnchors: vi.fn(),
  switcherQuery: vi.fn(),
} as unknown as LinkIpcAdapter;
const ipc = new Proxy({}, { get: () => async () => () => undefined }) as unknown as EditorIpcAdapter;

Range.prototype.getClientRects = () => [] as unknown as DOMRectList;

const CELL = "**b** *i* _j_ ~~s~~ ==h== `c`";
const DRAWN =
  '<strong class="serat-strong">b</strong> <em class="serat-em">i</em> <em class="serat-em">j</em> ' +
  '<del class="serat-strike">s</del> <mark class="serat-highlight">h</mark> <code class="serat-code">c</code>';

let wrapper: ReturnType<typeof mount>;
const view = () => (wrapper.vm as any).getView();

async function draw(note: string): Promise<HTMLElement> {
  wrapper = mount(CodeMirrorEditor, { attachTo: document.body, props: { ipc, linkIpc, livePreview: true } });
  await (wrapper.vm as any).loadNote(`start\n\n${note}\n\nend`, "n.md", "h");
  for (let i = 0; i < 4; i += 1) await flushPromises();
  return view().contentDOM as HTMLElement;
}

/** A link's own attributes are follow.ts's business. */
const bare = (el: Element): string => el.innerHTML.replace(/<a [^>]*>/g, "<a>");

afterEach(() => {
  wrapper.unmount();
  document.body.innerHTML = "";
});

describe("inline Markdown in drawn blocks", () => {
  it("in a header cell and a body cell, without the delimiters, and the file is unchanged", async () => {
    const note = `| ${CELL} | x |\n|---|---|\n| ${CELL} | plain |`;
    const content = await draw(note);
    expect(bare(content.querySelector("th")!)).toBe(DRAWN);
    expect(bare(content.querySelector("td")!)).toBe(DRAWN);
    expect(view().state.doc.toString()).toBe(`start\n\n${note}\n\nend`);
  });

  it("in a callout's title and body, across a line end, with a link inside and around", async () => {
    const content = await draw(`> [!note] ${CELL}\n> **two\n> lines** and *[[Alpha]]*\n> [**x** y](https://a.example/) \\*not\\*`);
    expect(bare(content.querySelector(".serat-callout-title-text")!)).toBe(DRAWN);
    expect(bare(content.querySelector(".serat-callout-body")!)).toBe(
      '<strong class="serat-strong">two<br>lines</strong> and <em class="serat-em"><a>Alpha</a></em><br>' +
        '<a><strong class="serat-strong">x</strong> y</a> *not*',
    );
  });

  it("`\\|` in a table row is a bar, in text and in code, and a link's alias by #414's rule", async () => {
    const content = await draw("| a |\n|---|\n| x \\| `y\\|z` **[[Alpha\\|shown]]** |");
    const cell = content.querySelector("td")!;
    expect(cell.textContent).toBe("x | y|z shown");
    expect(cell.querySelector("strong a")?.textContent).toBe("shown");
  });

  it("outside a table a code span keeps its backslash", async () => {
    const content = await draw("> [!note] `y\\|z`");
    expect(content.querySelector("code")!.textContent).toBe("y\\|z");
  });

  it("makes no element of what a note writes as HTML, and leaves block syntax and embeds as written", async () => {
    const written = ["<img src=x onerror=alert(1)>", "<b>b</b>", "![i](https://a.example/i.png)", "![[p.png]]", "- item", "# h"];
    const content = await draw(`| a |\n|---|\n${written.map((cell) => `| ${cell} |`).join("\n")}`);
    const cells = [...content.querySelectorAll("td")];
    expect(cells.map((cell) => cell.textContent)).toEqual(written);
    for (const cell of cells) expect(cell.children).toHaveLength(0);
  });
});

describe("links by their text (v1.35)", () => {
  const calls = () => (wrapper.emitted("external-link-click") ?? []).map((e) => (e as string[])[0]);
  const followed = () => (wrapper.emitted("follow-link") ?? []).map((e) => (e as any)[0].target);
  async function click(a: Element): Promise<void> {
    const init = { bubbles: true, composed: true, cancelable: true, button: 0, detail: 1 };
    for (const type of ["mousedown", "mouseup", "click"]) a.dispatchEvent(new MouseEvent(type, init));
    for (let i = 0; i < 4; i += 1) await flushPromises();
  }
  const cells = (content: Element) => [...content.querySelectorAll("td")] as HTMLElement[];
  const table = (...rows: string[]) => `| a |\n|---|\n${rows.map((row) => `| ${row} |`).join("\n")}`;

  it("a Markdown link to a note or file shows its label and is followed as in a paragraph", async () => {
    const content = await draw(table("[the **note**](Other.md)", "[h](#part)", "[e]()"));
    expect(cells(content).map((c) => c.textContent)).toEqual(["the note", "h", "e"]);
    for (const a of content.querySelectorAll("td a")) await click(a);
    expect(calls()).toEqual(["Other.md", "#part"]);
  });

  it("an embed that is no image shows its alias, else its target, and is followed as a link", async () => {
    const content = await draw(table("![[Alpha]]", "![[Alpha#Risks\\|the risks]]", "![[p.png]]"));
    expect(cells(content).map((c) => c.textContent)).toEqual(["Alpha", "the risks", "![[p.png]]"]);
    for (const a of content.querySelectorAll("td a")) await click(a);
    expect(followed()).toEqual(["Alpha", "Alpha#Risks"]);
  });

  it("inside a label a link is text: no link in a link, and one click makes one call", async () => {
    const content = await draw(
      table(
        "[a [[Target]] b](https://outer.example/)",
        "[see https://inner.example/x now](https://outer.example/)",
        "[<https://in.example/> ![[Alpha]]](https://outer.example/)",
      ),
    );
    expect(content.querySelector("a a")).toBeNull();
    expect(cells(content).map((c) => c.textContent)).toEqual(["a Target b", "see https://inner.example/x now", "https://in.example/ Alpha"]);
    for (const a of content.querySelectorAll("td a")) await click(a);
    expect(calls()).toEqual(Array(3).fill("https://outer.example/"));
    expect(followed()).toEqual([]);
  });

  it("a link labelled with an address goes to its destination", async () => {
    const content = await draw(table("[www.shown.example](https://dest.example/page)"));
    await click(content.querySelector("td a")!);
    expect(calls()).toEqual(["https://dest.example/page"]);
  });

  it("`\\|` is a bar in a highlight and in an address too", async () => {
    const content = await draw(table("==a\\|b==", "https://x.example/?a\\|b", "<https://y.example/?c\\|d>"));
    expect(cells(content).map((c) => c.textContent)).toEqual(["a|b", "https://x.example/?a|b", "https://y.example/?c|d"]);
    for (const a of content.querySelectorAll("td a")) await click(a);
    expect(calls()).toEqual(["https://x.example/?a|b", "https://y.example/?c|d"]);
  });

  it("brackets that are no link stay, in a cell, a callout and a paragraph; a footnote stays as written", async () => {
    const written = "[x] [sic] [a][b] [a][] [^1]";
    const content = await draw(`${table(written)}\n\n> [!note] ${written}\n> ${written}\n\npara ${written} end\n\n- [x] done`);
    expect(cells(content)[0]!.textContent).toBe(written);
    expect(content.querySelector(".serat-callout-title-text")!.textContent).toBe(written);
    expect(content.querySelector(".serat-callout-body")!.textContent).toBe(written);
    const lines = [...content.querySelectorAll(".cm-line")].map((l) => l.textContent);
    expect(lines).toContain("para [x] [sic] [a][b] [a][] 1 end");
    expect(lines.find((line) => line?.includes("done"))).toContain("[x] done"); // a task box, as before
  });

  it("a definition typed or removed later makes and unmakes the link, in the text and in a table", async () => {
    const content = await draw(`${table("[a][b] [C][]")}\n\npara [a][b] [C][] end`);
    const shown = () => [cells(content)[0]!.textContent, [...content.querySelectorAll(".cm-line")].map((l) => l.textContent).find((t) => t?.startsWith("para"))];
    expect(shown()).toEqual(["[a][b] [C][]", "para [a][b] [C][] end"]);
    const at = view().state.doc.length;
    view().dispatch({ changes: { from: at, insert: "\n\n[B]: https://b.example/\n[c]: Note.md" } });
    await flushPromises();
    expect(shown()).toEqual(["a C", "para a C end"]);
    view().dispatch({ changes: { from: at, to: view().state.doc.length } });
    await flushPromises();
    expect(shown()).toEqual(["[a][b] [C][]", "para [a][b] [C][] end"]);
  });

  it("a table is drawn again only when a label it names is defined or no longer defined", async () => {
    const content = await draw(`${table("[a][b]")}\n\nmiddle\n\n> [!note] t\n> [sic]\n\nend`);
    const drawn = () => [content.querySelector("table"), content.querySelector(".serat-callout")];
    const first = drawn();
    const at = view().state.doc.length;
    view().dispatch({ changes: { from: at, insert: "\n\n[other]: Note.md" } });
    await flushPromises();
    expect(drawn()[0]).toBe(first[0]);
    expect(drawn()[1]).toBe(first[1]);
    view().dispatch({ changes: { from: view().state.doc.length, insert: "\n[b]: Note.md" } });
    await flushPromises();
    expect(drawn()[0]).not.toBe(first[0]);
    expect(drawn()[1]).toBe(first[1]);
    expect(cells(content)[0]!.textContent).toBe("a");
  });

  it("a blank label stays as written, with no link to focus", async () => {
    const written = ["![[ ]]", "[[ ]]", "[](https://a.example/)", "[ ](Note.md)", "[a][ ]", "[ ]", "[]"];
    const content = await draw(table(...written));
    expect(cells(content).map((c) => c.textContent)).toEqual(written);
    expect(content.querySelector("td a")).toBeNull();
  });
});
