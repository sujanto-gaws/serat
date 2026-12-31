// FR-BIN-19: no route presents a non-Markdown file as editable. One test per route that reaches the App's
// open, with CSV, EML, TXT and DOCX, and `.markdown` as the note that must stay editable. ADR-0018
// Amendment 2: an online-only file with no viewer is not downloaded on open.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
const notLocal = new Set<string>();
let pending: { path: string; resolve: (v: unknown) => void } | null = null;
let tree: ((m: unknown) => void) | null = null;
const TEXT = "plain text of the file\n";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push({ cmd, args });
    const path = args.path as string;
    switch (cmd) {
      case "read_file":
        if (notLocal.has(path)) return Promise.reject({ kind: "not_local", path });
        return Promise.resolve({ path, text: TEXT, hash: "h" });
      case "asset_info":
        return Promise.resolve({
          path,
          mime: "application/octet-stream",
          bytes: 2048,
          viewable: false,
          sidecar_path: null,
          ...(notLocal.has(path) ? { local: false } : {}),
        });
      case "write_file":
        return Promise.resolve({ path, hash: "h", mtime_ms: 1, bytes: 9 });
      case "hydrate":
        return new Promise((resolve) => (pending = { path, resolve }));
      case "open_tree": {
        const channel = raw.onMessage as { onmessage: (m: unknown) => void };
        tree = (m) => channel.onmessage(m);
        return Promise.resolve();
      }
      default:
        return new Promise(() => {});
    }
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { default: BacklinksPane } = await import("@/panes/BacklinksPane.vue");
const { default: QuickSwitcher } = await import("@/overlays/QuickSwitcher.vue");
const { default: NotLocalFiles } = await import("@/hydrate/NotLocalFiles.vue");

let wrapper: VueWrapper;
const of = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const editor = () => wrapper.findComponent(CodeMirrorEditor);
const editorText = () => (editor().vm as unknown as { getText(): string }).getText();
const settle = async () => {
  for (let i = 0; i < 5; i += 1) await flushPromises();
};

async function start(open: string | null = null): Promise<void> {
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open, exit_after_ready: false } as never;
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await settle();
}

type Route = (path: string) => Promise<void>;
const routes: Array<[string, Route]> = [
  [
    "file tree",
    async (path) => {
      const kind = /\.(md|markdown)$/i.test(path) ? "note" : "asset";
      tree?.({ kind: "listing", dir: "", entries: [{ name: path, kind, sidecar: false }] });
      await settle();
      await wrapper.find(`[data-path="${path}"]`).trigger("click");
    },
  ],
  [
    "quick switcher",
    async (path) => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "o", code: "KeyO", ctrlKey: true }));
      await settle();
      wrapper.findComponent(QuickSwitcher).vm.$emit("open", { path, newTab: false, heading: null });
    },
  ],
  ["link in a query result, embed or transclusion", async (path) => void editor().vm.$emit("open-note", path, null)],
  ["backlinks pane", async (path) => void wrapper.findComponent(BacklinksPane).vm.$emit("open", { path, block: null })],
  ["online-only list", async (path) => void wrapper.findComponent(NotLocalFiles).vm.$emit("open", path, 2048)],
];
const followLink: Route = async (path) => void editor().vm.$emit("follow-link", { target: path, path });

beforeEach(() => {
  calls.length = 0;
  notLocal.clear();
  pending = null;
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

const ASSETS = ["data.csv", "mail.eml", "log.txt", "brief.docx"];

/** The pane, with nothing of the file read and no editor showing. */
function expectPane(path: string): void {
  expect(find("viewer-unsupported").exists(), path).toBe(true);
  expect(find("viewer-name").text()).toBe(path);
  expect(of("read_file").map((c) => c.args.path)).not.toContain(path);
  expect(editorText()).not.toContain(TEXT);
  expect((editor().element as HTMLElement).style.display).toBe("none");
}

describe.each([...routes, ["wikilink", followLink] as [string, Route]])("%s", (_name, route) => {
  it.each(ASSETS)("opens %s in the pane, never the editor", async (path) => {
    await start();
    await route(path);
    await settle();
    expectPane(path);
    expect(find("viewer-edit-meta").text()).toBe("Create metadata note");
  });

  it.each(ASSETS)("does not download an online-only %s until Download is pressed", async (path) => {
    notLocal.add(path);
    await start();
    await route(path);
    await settle();
    expectPane(path);
    expect(of("hydrate")).toHaveLength(0);
    await find("viewer-download").trigger("click");
    await settle();
    expect(of("hydrate").map((c) => c.args)).toEqual([{ path }]);
    notLocal.delete(path);
    pending!.resolve({ size: 2048 });
    await settle();
    expectPane(path);
    expect(find("viewer-download").exists()).toBe(false);
  });
});

describe.each(routes)("%s", (_name, route) => {
  it.each(["n.markdown", "N.MarkDown"])("still opens %s in the editor", async (path) => {
    await start();
    await route(path);
    await settle();
    pending?.resolve({ size: 2048 }); // the online-only list downloads a note first
    await settle();
    expect(of("read_file").map((c) => c.args.path)).toEqual([path]);
    expect(editorText()).toBe(TEXT);
    expect(find("viewer-host").exists()).toBe(false);
  });
});

describe.each([routes[2], ["wikilink", followLink] as [string, Route]])("focus: %s", (_name, route) => {
  const host = () => find("viewer-host").element;

  it.each(["data.csv", "paper.pdf", "photo.png"])("moves to the pane that shows %s", async (path) => {
    await start();
    await route(path);
    await settle();
    expect(document.activeElement).toBe(host());
  });

  it.each(["data.csv", "paper.pdf"])("moves to the pane again when %s is already in it", async (path) => {
    await start();
    await route(path);
    await settle();
    (document.activeElement as HTMLElement).blur();
    await route(path);
    await settle();
    expect(document.activeElement).toBe(host());
  });

  it("moves to the online-only pane of a PDF that has to be downloaded", async () => {
    notLocal.add("paper.pdf");
    await start();
    await route("paper.pdf");
    await settle();
    expect(document.activeElement).toBe(find("online-only").element);
  });
});

describe("launch and the pane", () => {
  it.each(ASSETS)("does not restore %s into the editor", async (path) => {
    await start(path);
    expect(of("read_file")).toHaveLength(0);
    expect(of("hydrate")).toHaveLength(0);
    expect(editorText()).not.toContain(TEXT);
  });

  it("restores a .markdown note", async () => {
    await start("n.markdown");
    expect(editorText()).toBe(TEXT);
  });

  it("Create metadata note makes the sidecar and opens that in the editor (FR-BIN-02)", async () => {
    await start();
    await routes[0][1]("data.csv");
    await settle();
    await find("viewer-edit-meta").trigger("click");
    await settle();
    expect(of("write_file").map((c) => c.args.path)).toEqual(["data.csv.md"]);
    expect(of("read_file").map((c) => c.args.path)).toEqual(["data.csv.md"]);
  });
});
