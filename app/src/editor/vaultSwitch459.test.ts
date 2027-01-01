// #459 S1 (FR-EDT-02, FR-NAV-01, NFR-SEC-01): what one vault's index answered is not used for another's note of the
// same path: the cache that both views share goes with the note that is closed.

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

const NOTE = "top\n\n[[N]] ![[w.png]] ![a](p.png)\n";

describe.each([["live preview", true], ["split preview", false]] as const)("after a vault switch, %s", (_view, livePreview) => {
  it("a note with the same path is answered anew, its pictures and its links", async () => {
    vi.useFakeTimers();
    const pinia = createPinia();
    setActivePinia(pinia);
    let vault = "a";
    const linkIpc = {
      resolveLinks: vi.fn(async ({ targets, addresses }: { targets: string[]; addresses?: string[] }) => [
        ...targets.map((target) => ({ target, path: `${vault}/${target === "N" ? "N.md" : target}`, subpath_found: null, via: "index" })),
        ...(addresses ?? []).map((target) => ({ target, path: `${vault}/${target}`, subpath_found: null, via: "index" })),
      ]),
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
    // `vaultId` stays as it is: closing the note alone has to do this.
    const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc, livePreview }, global: { plugins: [pinia] }, attachTo: document.body });
    const api = wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean>; closeNote(): void };
    const root = wrapper.element as HTMLElement;
    const content = () => [...root.querySelectorAll("*")].find((el) => el.shadowRoot)!.shadowRoot!.querySelector<HTMLElement>(".cm-content")!;
    const pane = () => (livePreview ? content() : root.querySelector<HTMLElement>(".serat-preview")!);
    const pictures = () => [...pane().querySelectorAll("img:not(.cm-widgetBuffer)")].map((img) => img.getAttribute("src"));
    const settle = async () => {
      for (let i = 0; i < 4; i += 1) {
        await vi.advanceTimersByTimeAsync(300);
        await flushPromises();
      }
    };
    const open = async () => {
      await api.loadNote(NOTE, "Home.md", "h");
      await settle();
      await vi.waitFor(() => expect(pictures()).toHaveLength(2));
    };
    const from = (which: string) => [`serat-asset://localhost/${which}/w.png`, `serat-asset://localhost/${which}/p.png`];

    await open();
    expect(pictures()).toEqual(from("a"));
    api.closeNote();
    vault = "b";
    await settle();
    await open();
    expect(pictures()).toEqual(from("b"));

    // Following the wikilink leads where the new vault's index says.
    if (!livePreview) {
      pane().querySelector("a[data-wikilink]")!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, detail: 1 }));
      await settle();
      const followed = wrapper.emitted("follow-link") as Array<[{ path: string | null }]>;
      expect(followed.at(-1)![0].path).toBe("b/N.md");
    }
    wrapper.unmount();
  });
});
