// #452 (FR-EDT-02, US-03): the split preview's lookups of one turn are one `resolve_links` call.

import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

const MISSING = 200;

describe("files the split preview does not find", () => {
  it("are asked for in one request, at first and at an index change", async () => {
    vi.useFakeTimers();
    setActivePinia(createPinia());
    const pinia = createPinia();
    let changed: () => void = () => undefined;
    const requests: string[][] = [];
    const linkIpc = {
      resolveLinks: vi.fn(async ({ targets }: { targets: string[] }) => {
        requests.push(targets);
        return targets.map((target) => ({ target, path: null, subpath_found: null, via: "index" }));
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
    const wrapper = mount(CodeMirrorEditor, {
      props: { ipc, linkIpc, livePreview: false },
      global: { plugins: [pinia] },
      attachTo: document.body,
    });
    const api = wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean> };
    const settle = async () => {
      await vi.advanceTimersByTimeAsync(1000);
      await flushPromises();
    };
    const note = Array.from({ length: MISSING }, (_, i) => `![[gone ${i}.png]]`).join("\n\n");
    await api.loadNote(`${note}\n`, "a.md", "h");
    await settle();
    expect(wrapper.text().match(/not loaded/g)).toHaveLength(MISSING);

    requests.length = 0;
    changed();
    await settle();
    expect(requests.map((targets) => targets.length)).toContain(MISSING);
    // The text view asks for what it draws, and may ask apart; no file is asked for on its own.
    expect(requests.filter((targets) => targets.length === 1)).toEqual([]);
    expect(requests.length).toBeLessThanOrEqual(2);
    wrapper.unmount();
  }, 60_000); // 200 embeds are drawn twice: over 5 s on a busy machine, under a fake clock too

  it("past 1,000 are asked in further requests, since the backend answers only the first 1,000 of one (S1)", async () => {
    vi.useFakeTimers();
    const pinia = createPinia();
    setActivePinia(pinia);
    const requests: number[] = [];
    const linkIpc = {
      resolveLinks: vi.fn(async ({ targets }: { targets: string[] }) => {
        requests.push(targets.length);
        return targets.slice(0, 1000).map((target) => ({ target, path: null, subpath_found: null, via: "index" }));
      }),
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
    const wrapper = mount(CodeMirrorEditor, {
      props: { ipc, linkIpc, livePreview: false },
      global: { plugins: [pinia] },
      attachTo: document.body,
    });
    const api = wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean> };
    const note = Array.from({ length: 1200 }, (_, i) => `![[gone ${i}.png]]`).join(" ");
    await api.loadNote(`${note}\n`, "a.md", "h");
    for (let i = 0; i < 4; i += 1) {
      await vi.advanceTimersByTimeAsync(1000);
      await flushPromises();
    }
    expect(wrapper.find(".serat-preview").text().match(/not loaded/g)).toHaveLength(1200);
    expect(requests).toContain(200);
    wrapper.unmount();
  }, 60_000);
});
