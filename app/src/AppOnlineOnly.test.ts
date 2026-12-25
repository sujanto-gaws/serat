// Online-only files in the App (ADR-0018 brief C and Amendment 1; FR-VLT-12, US-43, NFR-USE-01): one
// explicit open is one `hydrate`, then the ordinary open; restore, index changes and the list download nothing.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { CommandRegistry } from "@/editor/commands";

type Handler = (event: { payload: unknown }) => void;
const handlers = new Map<string, Handler[]>();
const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
const local = new Set<string>();
let pending: { path: string; resolve: (v: unknown) => void; reject: (e: unknown) => void } | null = null;
let tree: ((m: unknown) => void) | null = null;
const texts = new Map<string, string>();
/** Holds the next `read_file` of a local file until released (or failed). */
let hold = false;
let held: { release: () => void; fail: (e: unknown) => void } | null = null;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push({ cmd, args });
    const path = args.path as string;
    switch (cmd) {
      case "read_file": {
        if (!local.has(path)) return Promise.reject({ kind: "not_local", path });
        const file = { path, text: texts.get(path) ?? `# ${path}\n`, hash: "h" };
        if (!hold) return Promise.resolve(file);
        hold = false;
        return new Promise((resolve, reject) => (held = { release: () => resolve(file), fail: reject }));
      }
      case "resolve_links":
        return Promise.resolve(
          (args.targets as string[]).map((target) => ({ target, path: target, subpath_found: null, via: "index" })),
        );
      case "asset_info":
        return Promise.resolve({
          path,
          mime: "image/png",
          bytes: 2048,
          viewable: true,
          sidecar_path: null,
          ...(local.has(path) ? {} : { local: false }),
        });
      case "hydrate":
        return new Promise((resolve, reject) => (pending = { path, resolve, reject }));
      case "hydrate_cancel":
        pending?.reject({ kind: "not_local", path });
        return Promise.resolve();
      case "open_tree": {
        const channel = raw.onMessage as { onmessage: (m: unknown) => void };
        tree = (m) => channel.onmessage(m);
        return Promise.resolve();
      }
      case "not_local_list":
        return Promise.resolve({
          kind: "ready",
          value: {
            total: 1200,
            entries: [{ path: `p${args.offset as number}.md`, size: 4096, kind: "note" }],
          },
        });
      default:
        return new Promise(() => {});
    }
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: Handler) => {
    handlers.set(name, [...(handlers.get(name) ?? []), handler]);
    return Promise.resolve(() => undefined);
  }),
}));

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");

let wrapper: VueWrapper;
const emit = (name: string, payload: unknown) => handlers.get(name)?.forEach((h) => h({ payload }));
const of = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const status = (extra: object = {}) =>
  emit("index://status", { vault_id: "v1", state: { kind: "ready", note_count: 1 }, ...extra });

async function start(open: string | null = null): Promise<void> {
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open, exit_after_ready: false } as never;
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await flushPromises();
}

async function listing(entries: object[]): Promise<void> {
  tree?.({ kind: "listing", dir: "", entries });
  await flushPromises();
}
const file = (name: string, extra: object = {}) => ({ name, kind: "note", sidecar: false, ...extra });
const row = (path: string) => wrapper.find(`[data-path="${path}"]`);
async function click(path: string): Promise<void> {
  await row(path).trigger("click");
  await flushPromises();
}
const editorText = () => (wrapper.findComponent(CodeMirrorEditor).vm as unknown as { getText(): string }).getText();
async function arrive(): Promise<void> {
  local.add(pending!.path);
  pending!.resolve({ size: 2048 });
  await flushPromises();
}

beforeEach(() => {
  handlers.clear();
  calls.length = 0;
  local.clear();
  local.add("here.md");
  pending = null;
  hold = false;
  held = null;
  texts.clear();
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe("App: online-only files", () => {
  it("marks only `local === false` rows, with words for assistive technology", async () => {
    await start();
    await listing([file("away.md", { local: false }), file("here.md")]);
    expect(row("away.md").attributes("aria-label")).toBe("away, online only");
    expect(row("away.md").find('[data-testid="tree-online-only"]').exists()).toBe(true);
    expect(row("here.md").attributes("aria-label")).toBe("here");
    expect(row("here.md").find('[data-testid="tree-online-only"]').exists()).toBe(false);
  });

  it("shows nothing new where the platform gives no signal (Linux)", async () => {
    await start();
    status();
    await listing([file("here.md")]);
    await click("here.md");
    expect(find("tree-online-only").exists()).toBe(false);
    expect(find("not-local-count").exists()).toBe(false);
    expect(find("online-only").exists()).toBe(false);
    expect(of("hydrate")).toHaveLength(0);
    expect(of("read_file")).toHaveLength(1);
  });

  it("an explicit open makes one hydrate call, shows progress, then opens without taking focus", async () => {
    await start();
    await listing([file("away.md", { local: false })]);
    await click("away.md");
    await click("away.md"); // a second click while waiting asks nothing more
    expect(of("hydrate").map((c) => c.args)).toEqual([{ path: "away.md" }]);
    expect(find("online-only-text").text()).toBe("Downloading…");
    expect(find("online-only-progress").attributes("value")).toBeUndefined(); // indeterminate at zero bytes
    emit("vault://hydrating", { vault_id: "other", path: "away.md", bytes_so_far: 9, done: false });
    emit("vault://hydrating", { vault_id: "v1", path: "away.md", bytes_so_far: 3 * 1024 * 1024, done: false });
    await flushPromises();
    expect(find("online-only-amount").text()).toBe("3.0 MiB downloaded");
    emit("vault://hydrating", { vault_id: "v1", path: "away.md", done: true });
    await flushPromises();
    expect(find("online-only").exists()).toBe(true); // `done` decides nothing
    const focused = wrapper.find('[data-testid="file-tree"]').element as HTMLElement;
    focused.focus();
    await arrive();
    expect(find("online-only").exists()).toBe(false);
    expect(editorText()).toContain("away.md");
    expect(document.activeElement).toBe(focused);
    expect(of("read_file").every((c) => !("hydrate" in c.args))).toBe(true);
    expect(of("hydrate_cancel")).toHaveLength(0);
  });

  it("total_bytes on the event gives an open from the tree the size, then how far it is", async () => {
    await start();
    await listing([file("away.md", { local: false })]);
    await click("away.md");
    expect(find("online-only-amount").exists()).toBe(false); // the tree knows no size
    const total_bytes = 12 * 1024 * 1024;
    emit("vault://hydrating", { vault_id: "v1", path: "away.md", bytes_so_far: 0, total_bytes, done: false });
    await flushPromises();
    expect(find("online-only-amount").text()).toBe("12.0 MiB to download");
    expect(find("online-only-progress").attributes("value")).toBeUndefined();
    emit("vault://hydrating", { vault_id: "v1", path: "away.md", bytes_so_far: 3 * 1024 * 1024, total_bytes, done: false });
    await flushPromises();
    expect(find("online-only-amount").text()).toBe("3.0 MiB of 12.0 MiB");
    expect(find("online-only-progress").attributes("value")).toBe(String(3 * 1024 * 1024));
    expect(find("online-only-progress").attributes("max")).toBe(String(total_bytes));
  });

  it("Cancel leaves 'Stored online only', and Download asks once more", async () => {
    await start();
    await listing([file("away.md", { local: false })]);
    await click("away.md");
    await find("online-only-cancel").trigger("click");
    await flushPromises();
    expect(of("hydrate_cancel").map((c) => c.args)).toEqual([{ path: "away.md" }]);
    expect(find("online-only-text").text()).toBe("Stored online only");
    await find("online-only-download").trigger("click");
    await flushPromises();
    expect(of("hydrate")).toHaveLength(2);
    await arrive();
    expect(find("online-only").exists()).toBe(false);
  });

  it.each([
    [{ kind: "io", path: "away.md", message: "offline" }, "Couldn't download this file. Check your connection, then try again.", "Retry"],
    [{ kind: "not_found", path: "away.md" }, "This file is no longer on disk.", null],
    [{ kind: "path_escapes_vault", path: "away.md" }, "This file couldn't be opened.", "Retry"],
  ])("a failed download says why (%o)", async (error, text, button) => {
    await start();
    await listing([file("away.md", { local: false })]);
    await click("away.md");
    pending!.reject(error);
    await flushPromises();
    expect(find("online-only-text").text()).toBe(text);
    expect(find("online-only-download").exists() ? find("online-only-download").text() : null).toBe(button);
  });

  it("opening something else cancels, and the late answer opens nothing", async () => {
    await start();
    await listing([file("away.md", { local: false }), file("here.md")]);
    await click("away.md");
    const first = pending!;
    pending = null;
    await click("here.md");
    expect(of("hydrate_cancel")).toHaveLength(1);
    local.add("away.md");
    first.resolve({ size: 1 });
    await flushPromises();
    expect(find("online-only").exists()).toBe(false);
    expect(editorText()).toContain("here.md");
    expect(of("read_file").map((c) => c.args.path)).toEqual(["away.md", "here.md"]);
  });

  it("still not local after the download offers Download and does not loop", async () => {
    await start();
    await listing([file("away.md", { local: false })]);
    await click("away.md");
    pending!.resolve({ size: 1 });
    await flushPromises();
    expect(find("online-only-text").text()).toBe("Stored online only");
    expect(of("hydrate")).toHaveLength(1);
  });

  it("an online-only asset downloads with its size, then the viewer reads it", async () => {
    await start();
    await listing([{ name: "pic.png", kind: "asset", sidecar: false, local: false }]);
    await click("pic.png");
    expect(of("hydrate")).toHaveLength(1);
    emit("vault://hydrating", { vault_id: "v1", path: "pic.png", bytes_so_far: 1024, done: false });
    await flushPromises();
    expect(find("online-only-amount").text()).toBe("1.0 KiB of 2.0 KiB");
    expect(find("online-only-progress").attributes("value")).toBe("1024");
    await arrive();
    expect(find("online-only").exists()).toBe(false);
    expect(find("viewer-host").exists()).toBe(true);
    expect(of("hydrate")).toHaveLength(1);
  });

  it("restoring, index changes, and showing and paging the list download nothing; one Open is one call", async () => {
    await start("restored.md");
    expect(find("online-only-text").text()).toBe("Stored online only");
    status({ not_local: 1200 });
    emit("index://changed", { vault_id: "v1" });
    await flushPromises();
    expect(find("not-local-count").text()).toBe("1200 files online only");
    await find("not-local-count").trigger("click");
    await flushPromises();
    expect(find("not-local-range").text()).toBe("Showing 1–1 of 1200");
    await find("not-local-next").trigger("click");
    await flushPromises();
    await find("not-local-next").trigger("click");
    await flushPromises();
    await find("not-local-prev").trigger("click");
    await flushPromises();
    expect(of("not_local_list").map((c) => c.args)).toEqual(
      [0, 500, 1000, 500].map((offset) => ({ offset, limit: 500 })),
    );
    expect(of("hydrate")).toHaveLength(0);
    await find("not-local-open").trigger("click");
    await flushPromises();
    expect(of("hydrate").map((c) => c.args)).toEqual([{ path: "p500.md" }]);
    expect(find("not-local-panel").exists()).toBe(false);
  });

  // Reviewer BLOCKING on 92c9807: the re-open must not discard the read that follows the download.
  it.each(["tree", "list"])("re-opening from the %s while the read after a download is pending still opens it", async (from) => {
    await start();
    status({ not_local: 1 });
    await listing([file("p0.md", { local: false })]);
    await click("p0.md");
    hold = true;
    await arrive();
    expect(find("online-only").exists()).toBe(true);
    if (from === "tree") await click("p0.md");
    else {
      await find("not-local-count").trigger("click");
      await flushPromises();
      await find("not-local-open").trigger("click");
    }
    held!.release();
    await flushPromises();
    expect(find("online-only").exists()).toBe(false);
    expect(editorText()).toContain("p0.md");
    expect(of("hydrate")).toHaveLength(1);
  });

  it("a read that fails after the download shows the pane's words, not the error", async () => {
    await start();
    await listing([file("away.md", { local: false })]);
    await click("away.md");
    hold = true;
    await arrive();
    held!.fail({ kind: "io", path: "away.md", message: "boom" });
    await flushPromises();
    expect(find("online-only-text").text()).toContain("Couldn't download this file.");
    expect(wrapper.text()).not.toContain("boom");
  });

  // Embeds and transclusions of online-only files download nothing (their placeholder is #303).
  it("rendering a note that embeds and transcludes online-only files makes no hydrate call", async () => {
    texts.set("here.md", "intro\n\n![[away.png]]\n\n![[away]]\n\n![](away.png)\n\nend\n");
    await start();
    status({ not_local: 2 });
    await listing([file("here.md"), file("away.md", { local: false })]);
    await click("here.md");
    const registry = (wrapper.findComponent(CodeMirrorEditor).props() as { commands: CommandRegistry }).commands;
    for (const img of wrapper.findAll("img")) await img.trigger("error");
    await registry.execute("editor.toggle-live-preview", null); // split preview renders them too
    emit("index://changed", { vault_id: "v1" });
    await new Promise((r) => setTimeout(r, 300));
    await flushPromises();
    expect(of("resolve_links").length).toBeGreaterThan(0);
    expect(of("hydrate")).toHaveLength(0);
  });

  it("opening the listed file the editor already holds reads nothing again", async () => {
    await start();
    await listing([file("p0.md")]);
    local.add("p0.md");
    await click("p0.md");
    status({ not_local: 1 });
    await flushPromises();
    await find("not-local-count").trigger("click");
    await flushPromises();
    await find("not-local-open").trigger("click");
    await flushPromises();
    expect(of("read_file")).toHaveLength(1);
    expect(of("hydrate")).toHaveLength(0);
  });

  it("Esc cancels and focus moves to Download; a finished download moves no focus", async () => {
    await start();
    await listing([file("away.md", { local: false })]);
    await click("away.md");
    (find("online-only-cancel").element as HTMLElement).focus();
    await find("online-only-cancel").trigger("keydown", { key: "Escape" });
    await flushPromises();
    expect(of("hydrate_cancel")).toHaveLength(1);
    expect(document.activeElement).toBe(find("online-only-download").element);
    await find("online-only-download").trigger("click");
    (find("online-only").element as HTMLElement).focus();
    await arrive();
    expect(document.activeElement?.closest(".cm-editor") ?? null).toBeNull();
  });

  it("Ctrl+2 focuses the pane, and the palette commands download and cancel it", async () => {
    await start("restored.md");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "2", code: "Digit2", ctrlKey: true }));
    await flushPromises();
    expect(document.activeElement).toBe(find("online-only").element);
    const registry = (wrapper.findComponent(CodeMirrorEditor).props() as { commands: CommandRegistry }).commands;
    expect(await registry.execute("file.download-cancel", null)).toBe("No download is running here");
    expect(await registry.execute("vault.online-only", null)).toBe("No online-only files to show");
    expect(await registry.execute("file.download", null)).toBeNull();
    await flushPromises();
    expect(of("hydrate")).toHaveLength(1);
    expect(await registry.execute("file.download", null)).toBe("No online-only file here");
    expect(await registry.execute("file.download-cancel", null)).toBeNull();
    await flushPromises();
    expect(of("hydrate_cancel")).toHaveLength(1);
  });

  it("the pane is labelled by the file name, and shows the size before any bytes", async () => {
    await start();
    status({ not_local: 1 });
    await flushPromises();
    await find("not-local-count").trigger("click");
    await flushPromises();
    await find("not-local-open").trigger("click");
    await flushPromises();
    expect(find("online-only").attributes("aria-labelledby")).toBe("online-only-name");
    expect(find("online-only-amount").text()).toBe("4.0 KiB to download");
    expect(find("online-only-progress").attributes("aria-valuetext")).toBe("4.0 KiB to download");
    expect(find("online-only-progress").attributes("value")).toBeUndefined();
  });

  it("pressing a focused Download keeps focus in the pane, so Esc cancels", async () => {
    await start("restored.md");
    const download = find("online-only-download");
    (download.element as HTMLElement).focus();
    await download.trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(find("online-only").element);
    await find("online-only").trigger("keydown", { key: "Escape" });
    await flushPromises();
    expect(of("hydrate_cancel")).toHaveLength(1);
  });

  it.each([null, "p0.md"])("Open in the list leaves focus on the pane (waiting already: %s)", async (restored) => {
    await start(restored);
    status({ not_local: 1 });
    await flushPromises();
    await find("not-local-count").trigger("click");
    await flushPromises();
    const open = find("not-local-open");
    (open.element as HTMLElement).focus();
    await open.trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(find("online-only").element);
  });

  it("the count is hidden when absent or zero", async () => {
    await start();
    status({ not_local: 1 });
    await flushPromises();
    expect(find("not-local-count").text()).toBe("1 file online only");
    status({ not_local: 0 });
    await flushPromises();
    expect(find("not-local-count").exists()).toBe(false);
    status();
    await flushPromises();
    expect(find("not-local-count").exists()).toBe(false);
  });
});
