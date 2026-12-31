// A note with a byte order mark (#428, #425; FR-EDT-01, FR-EDT-02, NFR-CMP-02, NFR-REL-01). The editor keeps
// the mark as the first character of line 0 (ADR-0016 §1), so these keep it first in the file and keep the
// Markdown behind it drawn as Markdown. `it.fails`: each shows a fault of today. Make it `it` with the fix.

import { cursorDocStart, cursorLineBoundaryBackward, deleteCharForward, insertNewlineAndIndent, selectAll } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import { frontmatterEndLine } from "@/editor/reveal";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import { textFromString } from "@/editor/patches";

if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () =>
    ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 0, 0);
}

const BOM = "\uFEFF";
const NOTE = `${BOM}# Title\n\nbody\n`;

async function load(text: string): Promise<EditorView> {
  const ipc: EditorIpcAdapter = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    savePatch: vi.fn(),
    requestExternalDiff: vi.fn().mockResolvedValue(null),
    rebaseBuffer: vi.fn().mockResolvedValue([]),
    readFile: vi.fn(),
    writeFile: vi.fn(),
    onExternalChange: vi.fn().mockResolvedValue(() => undefined),
    onClosing: vi.fn().mockResolvedValue(() => undefined),
    flushAck: vi.fn().mockResolvedValue(undefined),
  };
  const wrapper = mount(CodeMirrorEditor, { props: { ipc }, attachTo: document.body });
  await (wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean> }).loadNote(text, "a.md", "h0");
  const host = wrapper.find(".cm-editor-host").element as HTMLElement;
  return EditorView.findFromDOM(host.shadowRoot!.querySelector(".cm-content") as HTMLElement)!;
}

/** What typing does: the selection is replaced. */
const type = (view: EditorView, text: string) => view.dispatch({ ...view.state.replaceSelection(text), userEvent: "input.type" });
const doc = (view: EditorView) => view.state.doc.toString();

describe("#428: the mark stays first in the file", () => {
  it.fails("when the user types in a note just opened", async () => {
    const view = await load(NOTE);
    type(view, "Z");
    expect(doc(view).startsWith(BOM)).toBe(true);
  });

  it.fails("when the user types at the start of the note (Ctrl+Home)", async () => {
    const view = await load(NOTE);
    view.dispatch({ selection: { anchor: view.state.doc.length } });
    cursorDocStart(view);
    type(view, "Z");
    expect(doc(view).startsWith(BOM)).toBe(true);
  });

  it.fails("when the user selects all and types", async () => {
    const view = await load(NOTE);
    selectAll(view);
    type(view, "Z");
    expect(doc(view).startsWith(BOM)).toBe(true);
  });

  it.fails("when the user deletes forward at the start", async () => {
    const view = await load(NOTE);
    deleteCharForward(view);
    expect(doc(view).startsWith(BOM)).toBe(true);
  });

  it.fails("when the user presses Home, then Enter", async () => {
    const view = await load(NOTE);
    view.dispatch({ selection: { anchor: 5 } });
    cursorLineBoundaryBackward(view);
    insertNewlineAndIndent(view);
    expect(doc(view).startsWith(BOM)).toBe(true);
  });
});

describe("#425: what the parser reads as properties is drawn as properties", () => {
  const end = (text: string) => frontmatterEndLine(textFromString(text));

  it.fails("behind a byte order mark", () => {
    expect(end(`${BOM}---\ntitle: x\n---\nbody\n`)).toBe(3);
  });

  it.fails("longer than 200 lines", () => {
    const keys = Array.from({ length: 230 }, (_, i) => `k${i}: v\n`).join("");
    expect(end(`---\n${keys}---\nbody\n`)).toBe(232);
  });

  it.fails("when the second line is ---, which closes nothing", () => {
    expect(end("---\n---\nkey: v\n---\nbody\n")).toBe(4);
  });
});
