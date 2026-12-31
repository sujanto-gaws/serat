// Embeds of online-only files (online-only-files.md, "Embeds, transclusions and previews"; FR-VLT-12, US-43,
// NFR-USE-01): drawing one downloads nothing; its Download is one `hydrate`, shared with the pane, and the
// arrival draws the content in place without moving focus.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { CommandRegistry } from "@/editor/commands";

type Handler = (event: { payload: unknown }) => void;
const handlers = new Map<string, Handler[]>();
const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
const away = new Set<string>();
const pending = new Map<string, { resolve: (v: unknown) => void; reject: (e: unknown) => void }>();
let tree: ((m: unknown) => void) | null = null;
let note = "";
/** Linux: `asset_info` answers carry no `local`. */
let noSignal = false;
/** What `asset_info` says the size is. */
let size = 2048;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push({ cmd, args });
    const path = args.path as string;
    switch (cmd) {
      case "read_file":
        if (away.has(path)) return Promise.reject({ kind: "not_local", path });
        return Promise.resolve({ path, text: path === "host.md" ? note : `# ${path}\n`, hash: "h" });
      case "resolve_links":
        return Promise.resolve(
          (args.targets as string[]).map((target) => ({
            target,
            path: target.includes(".") ? target : `${target.split("#")[0]}.md`,
            subpath_found: null,
            via: "index",
          })),
        );
      case "asset_info":
        return Promise.resolve({
          path,
          mime: "image/png",
          bytes: size,
          viewable: true,
          sidecar_path: null,
          ...(noSignal ? {} : { local: !away.has(path) }),
        });
      case "hydrate":
        return new Promise((resolve, reject) => pending.set(path, { resolve, reject }));
      case "hydrate_cancel":
        pending.get(path)?.reject({ kind: "not_local", path });
        return Promise.resolve();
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
const shadow = () => (document.querySelector(".cm-editor-host") as HTMLElement).shadowRoot!;
/** In the live editor (shadow root) or, in split mode, the preview. */
const all = (selector: string): HTMLElement[] => [
  ...shadow().querySelectorAll<HTMLElement>(selector),
  ...document.querySelectorAll<HTMLElement>(`.serat-preview ${selector}`),
];
const one = (selector: string) => all(selector)[0];
const source = () => shadow().querySelector(".cm-content")!.textContent;
const box = () => one('[data-testid="online-embed"]');
const button = () => box().querySelector("button")!;
const words = () => [...box().querySelectorAll(".serat-online-embed-text")].map((e) => e.textContent);
type Editor = {
  getText(): string;
  getView(): { state: { doc: { toString(): string } }; dispatch(spec: object): void };
};
const editor = () => wrapper.findComponent(CodeMirrorEditor).vm as unknown as Editor;
const registry = () => (wrapper.findComponent(CodeMirrorEditor).props() as { commands: CommandRegistry }).commands;
const elsewhere = () => {
  const target = wrapper.find('[data-testid="file-tree"]').element as HTMLElement;
  target.focus();
  return target;
};
const until = (check: () => void) => vi.waitFor(check, { timeout: 3000 });

async function arrive(path: string): Promise<void> {
  away.delete(path);
  pending.get(path)!.resolve({ size: 2048 });
  await flushPromises();
}

async function openHost(body: string, ...online: string[]): Promise<void> {
  note = `intro\n\n${body}\n\nend\n`;
  online.forEach((p) => away.add(p));
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open: "host.md", exit_after_ready: false } as never;
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await flushPromises();
}

/** A picture embed fails to load while online only; the placeholder follows. */
async function imagePlaceholder(body = "![[pic.png]]", ...online: string[]): Promise<void> {
  await openHost(body, "pic.png", ...online);
  await until(() => expect(one("img.serat-embed-widget")).toBeDefined());
  one("img.serat-embed-widget").dispatchEvent(new Event("error"));
  await until(() => expect(box()).toBeDefined());
}

beforeEach(() => {
  handlers.clear();
  calls.length = 0;
  away.clear();
  pending.clear();
  noSignal = false;
  size = 2048;
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe("online-only embeds", () => {
  it("an image: the placeholder, one download with size before bytes, then the picture in place", async () => {
    await imagePlaceholder();
    expect(box().querySelector(".serat-online-embed-name")!.textContent).toBe("pic.png");
    expect(words()).toEqual(["Stored online only", ""]);
    expect(button().textContent).toBe("Download");
    expect(button().getAttribute("aria-label")).toBe("Download pic.png");
    expect(box().querySelector(".serat-cloud svg")!.getAttribute("width")).toBe("16");
    expect(of("hydrate")).toHaveLength(0);
    expect(of("asset_info").every((c) => !("hydrate" in c.args))).toBe(true);

    button().click();
    await flushPromises();
    expect(of("hydrate").map((c) => c.args)).toEqual([{ path: "pic.png" }]);
    expect(words()).toEqual(["Downloading…", "2.0 KiB to download"]);
    expect(button().getAttribute("aria-label")).toBe("Cancel download of pic.png");
    emit("vault://hydrating", { vault_id: "v1", path: "pic.png", bytes_so_far: 1024, done: false });
    expect(words()).toEqual(["Downloading…", "1.0 KiB of 2.0 KiB"]);

    const focused = elsewhere();
    await arrive("pic.png");
    expect(box()).toBeUndefined();
    expect(one("img.serat-embed-widget").getAttribute("src")).toContain("pic.png");
    expect(document.activeElement).toBe(focused);
    expect(of("hydrate")).toHaveLength(1);
    expect(of("read_file")).toHaveLength(1); // the host note only
  });

  it("total_bytes on the event sizes the line; without any size it shows bytes only", async () => {
    size = 0;
    await imagePlaceholder();
    button().click();
    await flushPromises();
    expect(words()).toEqual(["Downloading…", ""]);
    emit("vault://hydrating", { vault_id: "v1", path: "pic.png", bytes_so_far: 1024, done: false });
    expect(words()).toEqual(["Downloading…", "1.0 KiB downloaded"]);
    emit("vault://hydrating", { vault_id: "v1", path: "pic.png", bytes_so_far: 1024, total_bytes: 4096, done: false });
    expect(words()).toEqual(["Downloading…", "1.0 KiB of 4.0 KiB"]);
  });

  it("completion moves no focus when the placeholder's button had it", async () => {
    await imagePlaceholder();
    button().focus();
    button().click();
    await flushPromises();
    expect(shadow().activeElement).toBe(button()); // the same button, now Cancel
    await arrive("pic.png");
    expect(shadow().activeElement).toBeNull();
    expect([document.body, null]).toContain(document.activeElement);
  });

  it.each(["button", "Escape"])("Cancel by %s: one hydrate_cancel, Download again, focus stays on it", async (how) => {
    await imagePlaceholder();
    button().focus();
    button().click();
    await flushPromises();
    if (how === "button") button().click();
    else button().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flushPromises();
    expect(of("hydrate_cancel").map((c) => c.args)).toEqual([{ path: "pic.png" }]);
    expect(words()[0]).toBe("Stored online only");
    expect(button().textContent).toBe("Download");
    expect(shadow().activeElement).toBe(button());
    button().click();
    await flushPromises();
    expect(of("hydrate")).toHaveLength(2);
  });

  it("a failed download offers Retry; a file that has gone shows the ordinary placeholder", async () => {
    await imagePlaceholder();
    button().click();
    pending.get("pic.png")!.reject({ kind: "io", path: "pic.png", message: "boom" });
    await flushPromises();
    expect(words()[0]).toBe("Couldn't download.");
    expect(button().getAttribute("aria-label")).toBe("Retry download of pic.png");
    button().click();
    pending.get("pic.png")!.reject({ kind: "not_found", path: "pic.png" });
    await flushPromises();
    expect(box()).toBeUndefined();
    expect(one(".serat-embed-placeholder").textContent).toBe("[image not loaded: pic.png]");
  });

  it("a PDF embed is a marked chip; activating it is the explicit open that downloads", async () => {
    await openHost("![[doc.pdf]]", "doc.pdf");
    await until(() => expect(one('[data-testid="online-embed-chip"]')).toBeDefined());
    const chip = one('[data-testid="online-embed-chip"]');
    expect(chip.textContent).toContain("Stored online only");
    expect(chip.getAttribute("aria-label")).toBe("Open doc.pdf, online only");
    expect(of("hydrate")).toHaveLength(0);
    chip.click();
    await until(() => expect(of("hydrate").map((c) => c.args)).toEqual([{ path: "doc.pdf" }]));
    expect(wrapper.find('[data-testid="online-only-text"]').text()).toBe("Downloading…");
  });

  it("a binary with no viewer offers Download in place and opens nothing", async () => {
    await openHost("![[data.zip]]", "data.zip");
    await until(() => expect(box()).toBeDefined());
    expect(one('[data-testid="online-embed-chip"]')).toBeUndefined();
    box().querySelector<HTMLElement>(".serat-online-embed-name")!.click(); // outside the button: nothing
    expect(of("hydrate")).toHaveLength(0);
    button().click();
    await flushPromises();
    expect(of("hydrate").map((c) => c.args)).toEqual([{ path: "data.zip" }]);
    expect(wrapper.find('[data-testid="online-only"]').exists()).toBe(false);
    await arrive("data.zip");
    await until(() => expect(box()).toBeUndefined());
    expect(wrapper.find('[data-testid="viewer-host"]').exists()).toBe(false);
    expect(of("read_file").map((c) => c.args.path)).toEqual(["host.md"]);
  });

  it("a transclusion offers Download in place; on arrival the source shows again and nothing is read", async () => {
    await openHost("![[away#Part]]", "away.md");
    await until(() => expect(box()).toBeDefined());
    expect(words()[0]).toBe("Stored online only");
    expect(of("hydrate")).toHaveLength(0);
    button().click();
    const focused = elsewhere();
    await arrive("away.md");
    await until(() => expect(box()).toBeUndefined());
    expect(source()).toContain("away#Part"); // the reveal rule hides the brackets off the caret line
    expect(document.activeElement).toBe(focused);
    expect(of("read_file").map((c) => c.args.path)).toEqual(["host.md"]);
  });

  it("split preview shows the placeholder too, and restores its own text on arrival", async () => {
    await openHost("![[away]]", "away.md");
    await registry().execute("editor.toggle-live-preview", null);
    await until(() => expect(document.querySelector('.serat-preview [data-testid="online-embed"]')).not.toBeNull());
    expect(of("hydrate")).toHaveLength(0);
    (document.querySelector(".serat-preview .serat-online-embed-button") as HTMLButtonElement).click();
    await flushPromises();
    expect(of("hydrate")).toHaveLength(1);
    await arrive("away.md");
    expect(document.querySelector('.serat-preview [data-testid="online-embed"]')).toBeNull();
    expect(document.querySelector(".serat-preview")!.textContent).toContain("away");
    expect(document.querySelector('.serat-preview a[data-wikilink="away"]')).not.toBeNull();
  });

  /** Types at the end and waits for split preview to draw it. */
  async function typeInSplit(word: string): Promise<void> {
    const view = editor().getView();
    view.dispatch({ changes: { from: view.state.doc.toString().length, insert: `\n${word}\n` } });
    await until(() => expect(document.querySelector(".serat-preview")!.textContent).toContain(word));
    await flushPromises();
  }

  it("split preview asks about each embed once until the index changes, however often it redraws", async () => {
    await openHost("![[here]]\n\n![[away]]", "away.md");
    await registry().execute("editor.toggle-live-preview", null);
    const marker = () => document.querySelectorAll('.serat-preview [data-testid="online-embed"]').length;
    await until(() => expect(marker()).toBe(1));
    calls.length = 0;
    for (const word of ["one", "two", "three", "four"]) {
      await typeInSplit(word);
      await until(() => expect(marker()).toBe(1));
    }
    expect(of("asset_info")).toHaveLength(0);
    emit("index://changed", { vault_id: "v1" });
    await typeInSplit("five");
    await typeInSplit("six");
    expect(of("asset_info").map((c) => c.args.path).sort()).toEqual(["away.md", "here.md"]);
  });

  it("an answer without `local` (Linux) ends the probing, also after the index changes", async () => {
    noSignal = true;
    await openHost("![[here]]");
    await until(() => expect(of("asset_info")).toHaveLength(1));
    await registry().execute("editor.toggle-live-preview", null);
    emit("index://changed", { vault_id: "v1" });
    await typeInSplit("one");
    await typeInSplit("two");
    expect(of("asset_info")).toHaveLength(1);
  });

  it("revealing the source destroys the widget and cancels nothing; the palette reaches the download", async () => {
    await imagePlaceholder();
    editor().getView().dispatch({ selection: { anchor: note.indexOf("pic") } });
    expect(box()).toBeUndefined();
    const run = (id: string) => registry().execute(id, null);
    await run("file.download");
    expect(of("hydrate")).toHaveLength(1);
    expect(of("hydrate_cancel")).toHaveLength(0);
    await run("file.download-cancel");
    expect(of("hydrate_cancel")).toHaveLength(1);
  });

  it("the pane takes over a pending download, and replacing that pane leaves it for the placeholder", async () => {
    await imagePlaceholder();
    button().click();
    await flushPromises();
    tree?.({
      kind: "listing",
      dir: "",
      entries: [
        { name: "pic.png", kind: "asset", sidecar: false, local: false },
        { name: "host.md", kind: "note", sidecar: false },
      ],
    });
    await flushPromises();
    await wrapper.find('[data-path="pic.png"]').trigger("click");
    await flushPromises();
    expect(wrapper.find('[data-testid="online-only-text"]').text()).toBe("Downloading…");
    await wrapper.find('[data-path="host.md"]').trigger("click");
    await flushPromises();
    expect(of("hydrate")).toHaveLength(1);
    expect(of("hydrate_cancel")).toHaveLength(0);
    expect(words()[0]).toBe("Downloading…");
  });

  it("replacing the host note cancels what only its placeholder waited for", async () => {
    await imagePlaceholder();
    button().click();
    await flushPromises();
    tree?.({ kind: "listing", dir: "", entries: [{ name: "other.md", kind: "note", sidecar: false }] });
    await flushPromises();
    await wrapper.find('[data-path="other.md"]').trigger("click");
    await flushPromises();
    expect(of("hydrate_cancel").map((c) => c.args)).toEqual([{ path: "pic.png" }]);
  });

  it("no locality signal (Linux): a failed picture and a transclusion look as they always have", async () => {
    noSignal = true;
    await openHost("![[pic.png]]\n\n![[away]]");
    await until(() => expect(one("img.serat-embed-widget")).toBeDefined());
    one("img.serat-embed-widget").dispatchEvent(new Event("error"));
    await new Promise((r) => setTimeout(r, 300));
    await flushPromises();
    expect(one(".serat-embed-placeholder").textContent).toBe("[image not loaded: pic.png]");
    expect(box()).toBeUndefined();
    expect(source()).toContain("away");
    expect(of("hydrate")).toHaveLength(0);
  });
});
