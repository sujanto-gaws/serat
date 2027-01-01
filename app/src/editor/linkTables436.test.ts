// #436 joined to #448: a link written into a table's cell, and the drawn table that shows it (FR-EDT-02, FR-EDT-03,
// FR-NAV-04).

import { EditorView } from "@codemirror/view";
import { mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
Range.prototype.getBoundingClientRect ??= () => new DOMRect(0, 0, 0, 0);
afterEach(() => {
  document.body.innerHTML = "";
});

const NOTE = "top\n\n| a |\n|---|\n| x |\n";
/** In the cell, before the `x`. */
const IN_CELL = NOTE.indexOf("| x") + 2;

async function insertInCell(path: string) {
  const linkIpc = {
    resolveLinks: vi.fn(async ({ targets }: { targets: string[] }) =>
      targets.map((target) => ({ target, path, subpath_found: null, via: "index" })),
    ),
    onIndexChanged: vi.fn(async () => () => undefined),
    onIndexStatus: vi.fn(async () => () => undefined),
  } as unknown as LinkIpcAdapter;
  const ipc = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    onExternalChange: vi.fn(async () => () => undefined),
    onClosing: vi.fn(async () => () => undefined),
    onClosingCancelled: vi.fn(async () => () => undefined),
  } as unknown as EditorIpcAdapter;
  const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc }, attachTo: document.body });
  const host = wrapper.find(".cm-editor-host").element as HTMLElement;
  const content = host.shadowRoot!.querySelector(".cm-content") as HTMLElement;
  const view = EditorView.findFromDOM(content)!;
  const api = wrapper.vm as unknown as {
    loadNote(t: string, p: string, h: string): Promise<boolean>;
    insertLink(file: { path: string; note: boolean }): Promise<string | false | null>;
  };
  await api.loadNote(NOTE, "n.md", "h");
  view.dispatch({ selection: { anchor: IN_CELL } });
  const said = await api.insertLink({ path, note: true });
  const text = view.state.doc.toString();
  view.dispatch({ selection: { anchor: 0 } }); // the table is drawn again
  const cell = content.querySelector(".serat-table-widget td")!;
  return { said, text, cell, wrapper };
}

describe("a link put into a table's cell", () => {
  it.each(["a#b.md", "a^b.md", "a|b.md", "a[b.md", "a]]b.md", "c#/n.md"])("a name with a sign that ends or cuts a link is refused: %s", async (path) => {
    const { said, text, wrapper } = await insertInCell(path);
    // `c#/n.md`: the name alone reaches it, so the folder's sign stands in the way of nothing.
    if (path === "c#/n.md") expect(text).toContain("| [[n]]x |");
    else {
      expect(said).toContain("cannot be linked");
      expect(text).toBe(NOTE);
    }
    wrapper.unmount();
  });

  it.each(["a*b*.md", "`a`.md", "a==b==.md", "<b>.md", "a~~b~~.md", "a](c).md", "a_b_.md"])("other signs are written, and drawn as that name: %s", async (path) => {
    const { said, text, cell, wrapper } = await insertInCell(path);
    const name = path.slice(0, -3);
    expect(said).toBeNull();
    expect(text).toContain(`| [[${name}]]x |`);
    expect(cell.querySelector("a")?.textContent).toBe(name);
    expect(cell.querySelectorAll("em, strong, code, mark, del")).toHaveLength(0);
    wrapper.unmount();
  });
});
