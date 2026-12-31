// Tasks #22/#23, editor half of #63: the clean close (NFR-REL-01, FR-EDT-01;
// architecture.md 3.1.1 item 6; contracts/ipc.rs `AppClosing`, `FlushAckArgs`).
// On `app://closing` the editor submits its pending patch set with `save_patch`
// and then calls `flush_ack`, exactly once, in every branch: clean, dirty,
// refused (StaleHash, never re-serialised: C-04), failed, too slow, wrong vault.

import { EditorView } from "@codemirror/view";
import { mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { AppClosing } from "@/ipc/generated/AppClosing";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import type { FileWritten } from "@/ipc/generated/FileWritten";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () =>
    ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 0, 0);
}

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const written = (hash: string): FileWritten => ({ path: "a.md", hash, mtime_ms: 0, bytes: 0 });
const flush = () => vi.advanceTimersByTimeAsync(0);
const closing = (vault_id = "vA", deadline_ms = 2000): AppClosing => ({ vault_id, deadline_ms });

function harness(overrides: Partial<EditorIpcAdapter> = {}, props: { vaultId?: string | null } = {}) {
  let fire: (c: AppClosing) => void = () => undefined;
  const unlisten = vi.fn();
  const order: string[] = [];
  const ipc: EditorIpcAdapter = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    savePatch: vi.fn(async () => {
      order.push("save");
      return written("h1");
    }),
    requestExternalDiff: vi.fn().mockResolvedValue(null),
    rebaseBuffer: vi.fn().mockResolvedValue([]),
    readFile: vi.fn(),
    writeFile: vi.fn(),
    onExternalChange: vi.fn(async (_h: (c: ExternalChange) => void) => () => undefined),
    onClosing: vi.fn(async (handler: (c: AppClosing) => void) => {
      fire = handler;
      return unlisten;
    }),
    flushAck: vi.fn(async () => {
      order.push("ack");
    }),
    ...overrides,
  };
  const linkIpc: LinkIpcAdapter = {
    resolveLinks: vi.fn().mockResolvedValue([]),
    noteAnchors: vi.fn(),
    switcherQuery: vi.fn(),
    onIndexChanged: vi.fn().mockResolvedValue(() => undefined),
  };
  const wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc, ...props }, attachTo: document.body });
  const host = wrapper.find(".cm-editor-host").element as HTMLElement;
  const view = EditorView.findFromDOM(host.shadowRoot!.querySelector(".cm-content") as HTMLElement)!;
  const api = wrapper.vm as unknown as {
    loadNote(t: string, p: string, h: string): Promise<boolean>;
    getText(): string;
    isDirty: boolean;
  };
  return { ipc, wrapper, view, api, order, unlisten, fire: (c: AppClosing) => fire(c) };
}

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("app://closing: flush, then flush_ack exactly once", () => {
  it("subscribes at mount and unsubscribes at unmount", async () => {
    const { ipc, wrapper, unlisten } = harness();
    await flush();
    expect(ipc.onClosing).toHaveBeenCalledTimes(1);
    wrapper.unmount();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("dirty: submits the pending patch set with save_patch, THEN acks, echoing the vault_id", async () => {
    const { ipc, api, view, order, fire, wrapper } = harness();
    await api.loadNote("one\ntwo", "a.md", "h0");
    view.dispatch({ changes: { from: 7, insert: "!" } });
    fire(closing("vA"));
    await flush();
    expect(ipc.savePatch).toHaveBeenCalledTimes(1);
    expect(ipc.savePatch).toHaveBeenCalledWith({
      path: "a.md",
      base_hash: "h0",
      patches: [{ from: { line: 1, col: 3 }, to: { line: 1, col: 3 }, insert: "!" }],
    });
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    expect(ipc.flushAck).toHaveBeenCalledWith({ vault_id: "vA" });
    expect(order).toEqual(["save", "ack"]);
    expect(api.isDirty).toBe(false);
    wrapper.unmount();
  });

  it("does not wait for the 1 s idle debounce, and the cancelled debounce does not save a second time", async () => {
    const { ipc, api, view, fire, wrapper } = harness();
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } }); // arms the idle timer
    fire(closing());
    await flush();
    expect(ipc.savePatch).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(5000);
    expect(ipc.savePatch).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("nothing pending: acks at once without saving", async () => {
    const { ipc, api, fire, wrapper } = harness();
    await api.loadNote("one", "a.md", "h0");
    fire(closing());
    await flush();
    expect(ipc.savePatch).not.toHaveBeenCalled();
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("no note open: acks at once", async () => {
    const { ipc, fire, wrapper } = harness();
    fire(closing());
    await flush();
    expect(ipc.savePatch).not.toHaveBeenCalled();
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("a duplicate event while the flush is running does not save or ack twice", async () => {
    const gate = deferred<FileWritten>();
    const { ipc, api, view, fire, wrapper } = harness({ savePatch: vi.fn().mockReturnValue(gate.promise) });
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } });
    fire(closing());
    fire(closing());
    await flush();
    expect(ipc.flushAck).not.toHaveBeenCalled(); // not before the save resolves
    gate.resolve(written("h1"));
    await flush();
    expect(ipc.savePatch).toHaveBeenCalledTimes(1);
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("a save already in flight is awaited first, then the coalesced remainder is issued, then the ack", async () => {
    const first = deferred<FileWritten>();
    const savePatch = vi
      .fn()
      .mockReturnValueOnce(first.promise)
      .mockResolvedValueOnce(written("h2"));
    const { ipc, api, view, order, fire, wrapper } = harness({ savePatch });
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } });
    await vi.advanceTimersByTimeAsync(1100); // idle save starts and hangs
    view.dispatch({ changes: { from: 4, insert: "?" } }); // typed meanwhile
    fire(closing());
    await flush();
    expect(ipc.flushAck).not.toHaveBeenCalled();
    first.resolve(written("h1"));
    await flush();
    expect(savePatch).toHaveBeenCalledTimes(2);
    expect(savePatch.mock.calls[1][0].base_hash).toBe("h1"); // the base the first save produced
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    expect(api.isDirty).toBe(false);
    expect(order.at(-1)).toBe("ack");
    wrapper.unmount();
  });

  it("StaleHash: acks anyway, keeps the buffer dirty and intact, and never re-serialises or recreates the note (C-04)", async () => {
    const savePatch = vi.fn().mockRejectedValue({ kind: "stale_hash", path: "a.md", current_hash: "hX" });
    const { ipc, api, view, fire, wrapper } = harness({ savePatch });
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } });
    fire(closing());
    await flush();
    expect(savePatch).toHaveBeenCalledTimes(1);
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    expect(ipc.writeFile).not.toHaveBeenCalled();
    expect(api.getText()).toBe("one!");
    expect(api.isDirty).toBe(true);
    wrapper.unmount();
  });

  it("a refused save (line endings would fuse) and a failed save both still ack, once each, with the buffer intact", async () => {
    for (const error of [{ kind: "line_endings_would_fuse" }, { kind: "io", message: "disk full" }, new Error("transport")]) {
      const savePatch = vi.fn().mockRejectedValue(error);
      const { ipc, api, view, fire, wrapper } = harness({ savePatch });
      await api.loadNote("one", "a.md", "h0");
      view.dispatch({ changes: { from: 3, insert: "!" } });
      fire(closing());
      await flush();
      expect(ipc.flushAck).toHaveBeenCalledTimes(1);
      expect(ipc.writeFile).not.toHaveBeenCalled();
      expect(api.getText()).toBe("one!");
      expect(api.isDirty).toBe(true);
      wrapper.unmount();
    }
  });

  it("a save that outlasts the deadline: NO early ack (it would end the core's wait and refuse the in-transit save); the ack follows the result, once", async () => {
    const gate = deferred<FileWritten>();
    const { ipc, api, view, fire, wrapper } = harness({ savePatch: vi.fn().mockReturnValue(gate.promise) });
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } });
    fire(closing("vA", 2000));
    await vi.advanceTimersByTimeAsync(5000); // well past the deadline; the core's bound is the backstop
    expect(ipc.flushAck).not.toHaveBeenCalled();
    gate.resolve(written("h1"));
    await vi.advanceTimersByTimeAsync(10);
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(5000);
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("exactly once, literally: a repeat event after the ack has completed is ignored too", async () => {
    const { ipc, api, view, fire, wrapper } = harness();
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } });
    fire(closing("vA"));
    await flush();
    fire(closing("vA"));
    await flush();
    expect(ipc.savePatch).toHaveBeenCalledTimes(1);
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("boot race: vault id not yet known, a dirty buffer still flushes and acks the event's id", async () => {
    const { ipc, api, view, order, fire, wrapper } = harness({}, { vaultId: null });
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } });
    fire(closing("vX"));
    await flush();
    expect(order).toEqual(["save", "ack"]);
    expect(ipc.flushAck).toHaveBeenCalledWith({ vault_id: "vX" });
    wrapper.unmount();
  });

  it("a flush_ack that rejects is swallowed (never fails by contract; the core's bound is the backstop)", async () => {
    const { ipc, api, fire, wrapper } = harness({ flushAck: vi.fn().mockRejectedValue(new Error("gone")) });
    await api.loadNote("one", "a.md", "h0");
    fire(closing());
    await flush();
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("a note deleted on disk is not recreated by a close: ack only", async () => {
    let send: (c: ExternalChange) => void = () => undefined;
    const { ipc, api, view, fire, wrapper } = harness({
      onExternalChange: vi.fn(async (h: (c: ExternalChange) => void) => {
        send = h;
        return () => undefined;
      }),
    });
    await api.loadNote("keep", "a.md", "h0");
    send({ kind: "deleted", vault_id: "vA", path: "a.md" });
    await flush();
    view.dispatch({ changes: { from: 4, insert: "!" } });
    fire(closing());
    await flush();
    expect(ipc.savePatch).not.toHaveBeenCalled();
    expect(ipc.writeFile).not.toHaveBeenCalled();
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });
});

describe("app://closing: vault ids are checked", () => {
  it("an event for another vault is ignored: no save, no ack", async () => {
    const { ipc, api, view, fire, wrapper } = harness({}, { vaultId: "vA" });
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } });
    fire(closing("vB"));
    await flush();
    expect(ipc.savePatch).not.toHaveBeenCalled();
    expect(ipc.flushAck).not.toHaveBeenCalled();
    fire(closing("vA")); // ours still works afterwards
    await flush();
    expect(ipc.flushAck).toHaveBeenCalledWith({ vault_id: "vA" });
    wrapper.unmount();
  });

  it("a vault switch: the OLD vault's event reaches the buffer that belongs to it, an ack for the new vault is never sent", async () => {
    const { ipc, api, view, fire, wrapper } = harness({}, { vaultId: "vA" });
    await api.loadNote("one", "a.md", "h0");
    view.dispatch({ changes: { from: 3, insert: "!" } });
    await wrapper.setProps({ vaultId: "vB" }); // the view has already moved on to B
    fire(closing("vB"));
    await flush();
    expect(ipc.flushAck).not.toHaveBeenCalled();
    fire(closing("vA"));
    await flush();
    expect(ipc.savePatch).toHaveBeenCalledTimes(1);
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    expect(ipc.flushAck).toHaveBeenCalledWith({ vault_id: "vA" });
    wrapper.unmount();
  });

  it("a buffer opened before the vault id was known adopts the first id learned", async () => {
    const { ipc, api, fire, wrapper } = harness();
    await api.loadNote("one", "a.md", "h0");
    await wrapper.setProps({ vaultId: "vA" });
    fire(closing("vB"));
    await flush();
    expect(ipc.flushAck).not.toHaveBeenCalled();
    fire(closing("vA"));
    await flush();
    expect(ipc.flushAck).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });
});

describe("#436: Insert link while the index is asked", () => {
  it("writes nothing into a note opened meanwhile", async () => {
    const answer = deferred<Array<{ target: string; path: string; subpath_found: null; via: "index" }>>();
    const { wrapper, view, api } = harness();
    const { linkIpc } = wrapper.props() as { linkIpc: LinkIpcAdapter };
    vi.mocked(linkIpc.resolveLinks).mockReturnValueOnce(answer.promise);
    await api.loadNote("first\n", "a.md", "h0");
    const insert = (wrapper.vm as unknown as { insertLink(f: { path: string; note: boolean }): Promise<unknown> }).insertLink;
    const pending = insert({ path: "b.md", note: true });
    await api.loadNote("second\n", "c.md", "h1");
    answer.resolve([{ target: "b", path: "b.md", subpath_found: null, via: "index" }]);
    expect(await pending).toBeNull();
    expect(view.state.doc.toString()).toBe("second\n");
    vi.mocked(linkIpc.resolveLinks).mockResolvedValueOnce([{ target: "b", path: "b.md", subpath_found: null, via: "index" }]);
    await insert({ path: "b.md", note: true }); // asked from the note now open
    expect(view.state.doc.toString()).toBe("[[b]]second\n");
  });
});

describe("#436 round 2: what Insert link and a drop write after waiting", () => {
  type Answer = Array<{ target: string; path: string | null; subpath_found: null; via: "index" | "tree" }>;
  type Ins = (f: { path: string; note: boolean }) => Promise<unknown>;
  const answers = (paths: Record<string, string>, via: "index" | "tree" = "index") => async ({ targets }: { targets: string[] }): Promise<Answer> =>
    targets.map((target) => ({ target, path: paths[target] ?? null, subpath_found: null, via }));

  async function waiting(overrides: Partial<EditorIpcAdapter> = {}) {
    const answer = deferred<Answer>();
    const h = harness(overrides, { vaultId: "vA" });
    const { linkIpc } = h.wrapper.props() as unknown as { linkIpc: LinkIpcAdapter };
    vi.mocked(linkIpc.resolveLinks).mockReturnValueOnce(answer.promise);
    await h.api.loadNote("one two three", "a.md", "h0");
    const insert = (h.wrapper.vm as unknown as { insertLink: Ins }).insertLink;
    const pending = insert({ path: "b.md", note: true });
    const arrive = async (path: string | null = "b.md") => {
      answer.resolve([{ target: "b", path, subpath_found: null, via: "index" }]);
      return pending;
    };
    return { ...h, linkIpc, insert, arrive };
  }

  it.each([
    ["selected text", (view: EditorView) => view.dispatch({ selection: { anchor: 4, head: 13 } })],
    ["moved the caret", (view: EditorView) => view.dispatch({ selection: { anchor: 3 } })],
    ["typed", (view: EditorView) => view.dispatch({ changes: { from: 13, insert: "!" }, userEvent: "input.type" })],
  ])("nothing, and no line, when the person %s meanwhile", async (_, act) => {
    const { view, arrive } = await waiting();
    act(view);
    const text = view.state.doc.toString();
    expect(await arrive()).toBeNull();
    expect(view.state.doc.toString()).toBe(text);
  });

  it.each([
    ["b.md", "\u201Cb\u201D was not linked: the note changed meanwhile. Choose it again."],
    [null, "\u201Cb\u201D was not linked: Serat could not check where the link would lead. Try again."],
  ])("after a merge from disk alone, nothing, and a line (answer %s)", async (path, line) => {
    let outside: (c: ExternalChange) => void = () => undefined;
    const { view, arrive } = await waiting({
      onExternalChange: vi.fn(async (h: (c: ExternalChange) => void) => {
        outside = h;
        return () => undefined;
      }),
    });
    const end = { line: 0, col: 13 };
    outside({ kind: "changed", vault_id: "vA", path: "a.md", base_hash: "h0", new_hash: "h2", edits: [{ from: end, to: end, insert: " four" }], whole: false });
    await flush();
    expect(view.state.doc.toString()).toBe("one two three four");
    expect(await arrive(path)).toBe(line);
    expect(view.state.doc.toString()).toBe("one two three four");
  });

  it("asks the new vault, and keeps no answer across the switch", async () => {
    const h = harness({}, { vaultId: "vA" });
    const { linkIpc } = h.wrapper.props() as unknown as { linkIpc: LinkIpcAdapter };
    const insert = (h.wrapper.vm as unknown as { insertLink: Ins }).insertLink;
    vi.mocked(linkIpc.resolveLinks).mockImplementation(answers({ n: "d/n.md" }));
    await h.api.loadNote("A", "README.md", "h0");
    await insert({ path: "d/n.md", note: true });
    expect(h.view.state.doc.toString()).toBe("[[n]]A");
    await h.wrapper.setProps({ vaultId: "vB" });
    vi.mocked(linkIpc.resolveLinks).mockImplementation(answers({ n: "n.md", "d/n": "d/n.md" }));
    (h.wrapper.vm as unknown as { closeNote(): void }).closeNote(); // as a vault switch does
    await h.api.loadNote("B", "README.md", "h9");
    await insert({ path: "d/n.md", note: true });
    expect(h.view.state.doc.toString()).toBe("[[d/n]]B");
  });

  it("writes the whole path from the tree, and the short form as soon as the index answers", async () => {
    const h = harness();
    const { linkIpc } = h.wrapper.props() as unknown as { linkIpc: LinkIpcAdapter };
    const insert = (h.wrapper.vm as unknown as { insertLink: Ins }).insertLink;
    vi.mocked(linkIpc.resolveLinks).mockImplementation(answers({ "c.pdf": "c.pdf.md", "c.pdf.md": "c.pdf.md" }, "tree"));
    await h.api.loadNote("", "a.md", "h0");
    await insert({ path: "c.pdf.md", note: true });
    expect(h.view.state.doc.toString()).toBe("[[c.pdf.md]]");
    vi.mocked(linkIpc.resolveLinks).mockImplementation(answers({ "c.pdf": "c.pdf", "c.pdf.md": "c.pdf.md" }));
    await insert({ path: "c.pdf.md", note: true }); // no `index://changed` has come
    expect(h.view.state.doc.toString()).toBe("[[c.pdf.md]][[c.pdf.md]]");
  });

  it.each(["null", "[]", "3", '{"path":""}', "{"])("a drop carrying %s does nothing and throws nothing", async (carried) => {
    const h = harness();
    await h.api.loadNote("one", "a.md", "h0");
    const errors: unknown[] = [];
    const caught = (event: ErrorEvent) => void errors.push(event.error);
    window.addEventListener("error", caught);
    drop(h.view, carried);
    window.removeEventListener("error", caught);
    expect(errors).toEqual([]);
    expect(h.wrapper.emitted("drop-file")).toBeUndefined();
  });

  it("a drop with no note open is handed on, so that the reason is said", () => {
    const h = harness();
    drop(h.view, JSON.stringify({ path: "b.md", note: true }));
    expect(h.wrapper.emitted("drop-file")).toEqual([[{ path: "b.md", note: true }]]);
  });

  function drop(view: EditorView, carried: string): void {
    vi.spyOn(view, "posAtCoords").mockReturnValue(0 as never);
    const event = new MouseEvent("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "dataTransfer", { value: { getData: () => carried, files: [] } });
    view.contentDOM.dispatchEvent(event);
  }
});
