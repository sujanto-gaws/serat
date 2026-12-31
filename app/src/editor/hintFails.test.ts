// A hint that throws costs the hint, never the view (#440; NFR-REL-01).

import { flushPromises, mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import Preview from "@/editor/Preview.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";

vi.mock("@/editor/address", async (original) => ({
  ...(await original<typeof import("@/editor/address")>()),
  addressTooltip: () => {
    throw new URIError("URI malformed");
  },
}));

const ipc = new Proxy({}, { get: () => async () => () => undefined }) as unknown as EditorIpcAdapter;
Range.prototype.getClientRects = () => [] as unknown as DOMRectList;

describe("a failing address hint", () => {
  it("leaves a table drawn and the note editable", async () => {
    const wrapper = mount(CodeMirrorEditor, { attachTo: document.body, props: { ipc, livePreview: true } });
    const api = wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean>; getView(): any; getText(): string };
    await api.loadNote("x\n\n| a |\n|---|\n| [w](mailto:a@b.example) |\n", "n.md", "h");
    await flushPromises();
    expect(api.getView().contentDOM.querySelector("td a")?.textContent).toBe("w");
    api.getView().dispatch({ changes: { from: 1, insert: "ZQ" } });
    expect(api.getText().startsWith("xZQ")).toBe(true);
    wrapper.unmount();
  });

  it("leaves the split preview drawn", async () => {
    const wrapper = mount(Preview, { attachTo: document.body, props: { source: "[w](mailto:a@b.example)\n\nafter", debounceMs: 0 } });
    await vi.waitFor(() => expect(wrapper.element.textContent).toContain("after"));
    wrapper.unmount();
  });
});
