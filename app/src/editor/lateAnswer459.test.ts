// #459 S2 (FR-EDT-02, FR-NAV-01): an answer the file tree gave, arriving after the index's own, is not drawn over it.

import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

it("a held-back answer from before an invalidation leaves the picture and the link as the index gave them", async () => {
  vi.useFakeTimers();
  const pinia = createPinia();
  setActivePinia(pinia);
  let changed: () => void = () => undefined;
  let release: () => void = () => undefined;
  let calls = 0;
  const answer = (targets: string[], addresses: string[], via: "tree" | "index") =>
    [...targets, ...addresses].map((target) => ({ target, path: via === "index" ? `x/${target}` : null, subpath_found: null, via }));
  const linkIpc = {
    resolveLinks: vi.fn(({ targets, addresses = [] }: { targets: string[]; addresses?: string[] }) => {
      calls += 1;
      if (calls > 1) return Promise.resolve(answer(targets, addresses, "index"));
      return new Promise((done) => (release = () => done(answer(targets, addresses, "tree"))));
    }),
    onIndexChanged: vi.fn(async (handler: () => void) => {
      changed = handler;
      return () => undefined;
    }),
    onIndexStatus: vi.fn(async () => () => undefined),
  } as unknown as LinkIpcAdapter;
  const ipc = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    onExternalChange: vi.fn(async () => () => undefined),
    onClosing: vi.fn(async () => () => undefined),
    onClosingCancelled: vi.fn(async () => () => undefined),
  } as unknown as EditorIpcAdapter;
  const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc }, global: { plugins: [pinia] }, attachTo: document.body });
  const api = wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean> };
  const settle = async () => {
    for (let i = 0; i < 4; i += 1) {
      await vi.advanceTimersByTimeAsync(300);
      await flushPromises();
    }
  };
  await api.loadNote("top\n\n[[N]] ![a](p.png)\n", "Home.md", "h");
  await settle();
  expect(calls).toBe(1);
  changed();
  await settle();
  const content = [...(wrapper.element as HTMLElement).querySelectorAll("*")].find((el) => el.shadowRoot)!.shadowRoot!.querySelector(".cm-content")!;
  const drawn = () => [content.querySelector("img:not(.cm-widgetBuffer)") !== null, content.querySelector(".serat-link-resolved") !== null];
  expect(drawn()).toEqual([true, true]);
  release();
  await settle();
  expect(drawn()).toEqual([true, true]);
  wrapper.unmount();
});
