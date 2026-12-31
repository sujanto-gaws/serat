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
    const written = ["<img src=x onerror=alert(1)>", "<b>b</b>", "![i](https://a.example/i.png)", "![[Alpha]]", "[n](Note.md)", "- item", "# h"];
    const content = await draw(`| a |\n|---|\n${written.map((cell) => `| ${cell} |`).join("\n")}`);
    const cells = [...content.querySelectorAll("td")];
    expect(cells.map((cell) => cell.textContent)).toEqual(written);
    for (const cell of cells) expect(cell.children).toHaveLength(0);
  });
});
