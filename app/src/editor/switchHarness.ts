// The editor mounted over a mocked backend, for the tests of tasks #390 and #391.

import { EditorView } from "@codemirror/view";
import { mount } from "@vue/test-utils";
import { vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { AppClosing } from "@/ipc/generated/AppClosing";
import type { ClosingCancelled } from "@/ipc/generated/ClosingCancelled";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import type { FileWritten } from "@/ipc/generated/FileWritten";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () =>
    ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 0, 0);
}

export function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

export const written = (hash: string): FileWritten => ({ path: "a.md", hash, mtime_ms: 0, bytes: 0 });
export const tick = () => vi.advanceTimersByTimeAsync(0);
export const IO = { kind: "io", path: "a.md", message: "disk full" };
export const STALE = { kind: "stale_hash", path: "a.md", current_hash: "h9" };
export const closing = (attempt = 1, vault_id = "vA"): AppClosing => ({ vault_id, deadline_ms: 2000, attempt });

export function changed(new_hash: string, base_hash: string, col: number, insert: string): ExternalChange {
  const at = { line: 0, col };
  return { kind: "changed", path: "a.md", vault_id: "vA", base_hash, new_hash, edits: [{ from: at, to: at, insert }], whole: false };
}

export function harness(overrides: Partial<EditorIpcAdapter> = {}) {
  let close: (c: AppClosing) => void = () => undefined;
  let cancel: (c: ClosingCancelled) => void = () => undefined;
  let external: (c: ExternalChange) => void = () => undefined;
  const ipc: EditorIpcAdapter = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    savePatch: vi.fn(async () => written("h1")),
    requestExternalDiff: vi.fn().mockResolvedValue(null),
    rebaseBuffer: vi.fn().mockResolvedValue([]),
    readFile: vi.fn(),
    writeFile: vi.fn(),
    onExternalChange: vi.fn(async (h: (c: ExternalChange) => void) => {
      external = h;
      return () => undefined;
    }),
    onClosing: vi.fn(async (h: (c: AppClosing) => void) => {
      close = h;
      return () => undefined;
    }),
    onClosingCancelled: vi.fn(async (h: (c: ClosingCancelled) => void) => {
      cancel = h;
      return () => undefined;
    }),
    flushAck: vi.fn().mockResolvedValue(undefined),
    ...overrides,
  };
  const linkIpc: LinkIpcAdapter = {
    resolveLinks: vi.fn().mockResolvedValue([]),
    noteAnchors: vi.fn(),
    switcherQuery: vi.fn(),
    onIndexChanged: vi.fn().mockResolvedValue(() => undefined),
  };
  const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc, vaultId: "vA" }, attachTo: document.body });
  const host = wrapper.find(".cm-editor-host").element as HTMLElement;
  const view = EditorView.findFromDOM(host.shadowRoot!.querySelector(".cm-content") as HTMLElement)!;
  const api = wrapper.vm as unknown as {
    loadNote(t: string, p: string, h: string): Promise<boolean>;
    getText(): string;
    insertLink(file: { path: string; note: boolean }): Promise<string | false | null>;
    switchRefusal(): { path: string; cause: string } | null;
    unsafeToClose(): Promise<{ path: string; cause: string } | null>;
  };
  const type = (insert: string, at = view.state.doc.length) =>
    view.dispatch({ changes: { from: at, insert }, selection: { anchor: at + insert.length }, userEvent: "input.type" });
  /** The answer of each attempt, in order: `saved`. */
  const acks = () => vi.mocked(ipc.flushAck).mock.calls.map(([a]) => a.saved);
  return {
    ipc,
    wrapper,
    view,
    api,
    type,
    acks,
    close: async (attempt = 1, vault_id = "vA") => {
      close(closing(attempt, vault_id));
      await tick();
    },
    cancel: async (attempt = 1) => {
      cancel({ vault_id: "vA", attempt });
      await tick();
    },
    external: async (c: ExternalChange) => {
      external(c);
      await tick();
    },
    async open(text = "one") {
      await api.loadNote(text, "a.md", "h0");
      await tick();
    },
    readOnly: () => view.state.readOnly,
    click: async (id: string) => {
      await wrapper.get(`[data-testid="${id}"]`).trigger("click");
      await tick();
    },
  };
}
