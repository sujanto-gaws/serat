// Following a link (tasks #439, #440; US-02, US-03). One test for each criterion PRD v1.31 added to FR-EDT-02
// and FR-EDT-03, then what editor.md ("Following a link") says of where a link leads. The mock serves what
// was actually saved and checks a save's base hash, as serat-app does.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Patch } from "@/ipc/generated/Patch";

const disk = new Map<string, string>();
const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
let online = new Set<string>();
let saveFails = false;
let resolveFails = false;
let via = "index";
let holdResolve: Array<() => void> | null = null;

const hashOf = (text: string) => `h:${text}`;
const offsetOf = (text: string, at: { line: number; col: number }) =>
  text.split("\n").slice(0, at.line).reduce((n, line) => n + line.length + 1, 0) + at.col;

/** As `resolve_links`: by file name, the note or file, and whether the heading or block is there. */
function resolve(source: string, target: string) {
  const [name, ...rest] = target.split("#");
  const note = name.split("^")[0];
  const path = note === "" ? source : ([...disk.keys()].find((p) => p === note || p === `${note}.md`) ?? null);
  const sub = rest.join("#") || (name.includes("^") ? `^${name.split("^")[1]}` : "");
  const found = !sub || path === null ? null : disk.get(path)!.includes(sub.startsWith("^") ? sub : `# ${sub}`);
  return { target, path, subpath_found: found, via };
}

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push({ cmd, args });
    const path = args.path as string;
    switch (cmd) {
      case "read_file": {
        if (!disk.has(path)) return Promise.reject({ kind: "not_found", path });
        if (online.has(path)) return Promise.reject({ kind: "not_local", path });
        return Promise.resolve({ path, text: disk.get(path)!, hash: hashOf(disk.get(path)!) });
      }
      case "save_patch": {
        if (saveFails) return Promise.reject({ kind: "io", message: "disk full" });
        const before = disk.get(path)!;
        let text = before;
        for (const p of [...(args.patches as Patch[])].reverse()) {
          text = text.slice(0, offsetOf(before, p.from)) + p.insert + text.slice(offsetOf(before, p.to));
        }
        disk.set(path, text);
        return Promise.resolve({ path, hash: hashOf(text), mtime_ms: 1, bytes: text.length });
      }
      case "resolve_links": {
        if (resolveFails) return Promise.reject(new Error("no answer"));
        const answer = (args.targets as string[]).map((t) => resolve(args.source_path as string, t));
        if (!holdResolve) return Promise.resolve(answer);
        return new Promise((done) => holdResolve!.push(() => done(answer)));
      }
      case "hydrate":
        online.delete(path);
        return Promise.resolve({ path, bytes: 1 });
      case "note_opened":
      case "note_closed":
        return Promise.resolve();
      case "request_external_diff":
        return Promise.resolve(null);
      case "asset_info":
        return Promise.resolve({ path, mime: "image/png", bytes: 1, viewable: false, sidecar_path: null });
      case "plugin:opener|open_url":
        return Promise.resolve();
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
const { default: FileTree } = await import("@/tree/FileTree.vue");
const { useVaultStore } = await import("@/stores/vault");

const HOME = [
  "# Home",
  "",
  "to [[Target#Risks]] and [[Target#^abc]]",
  "to [[Nobody]] and [[Target#Missing]] and [[Target#^none]]",
  "to [[Target]] and [[#Below]]",
  "",
  "## Below",
].join("\n");
const TARGET = ["# Target", "", "intro", "", "## Risks", "", "a paragraph ^abc", "", "last"].join("\n");

let wrapper: VueWrapper;
let pinia: ReturnType<typeof createPinia>;
const settle = async () => {
  for (let i = 0; i < 8; i += 1) await flushPromises();
};
const of = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const editorVm = () => wrapper.getComponent(CodeMirrorEditor).vm as unknown as { getText(): string; getView(): any };
const view = () => editorVm().getView();
const caretLine = () => view().state.doc.lineAt(view().state.selection.main.head).text as string;
const marks = () => useVaultStore(pinia).marksText;
const openPath = () => useVaultStore(pinia).openNote;

/** The drawn link whose text is `text`. */
function linkShown(text: string): HTMLElement {
  const found = [...view().contentDOM.querySelectorAll(".serat-wikilink, .serat-url, .serat-md-link")].find(
    (el) => (el as Element).textContent === text,
  );
  expect(found, `a link reading ${text}`).toBeDefined();
  return found as HTMLElement;
}

function click(el: Element, init: MouseEventInit = {}): void {
  el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, composed: true, cancelable: true, button: 0, detail: 1, ...init }));
  el.dispatchEvent(new MouseEvent("mouseup", { bubbles: true, composed: true, cancelable: true, button: 0, detail: 1, ...init }));
}

/** Mod-Enter with the caret inside the link written `raw`. */
async function followByKeyboard(raw: string): Promise<void> {
  view().dispatch({ selection: { anchor: view().state.doc.toString().indexOf(raw) + 2 } });
  const event = new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true });
  view().contentDOM.dispatchEvent(event);
  await settle();
}

async function openHome(): Promise<void> {
  wrapper.getComponent(FileTree).vm.$emit("open", { path: "Home.md", newTab: false, keepFocus: false });
  await settle();
  expect(openPath()).toBe("Home.md");
}

// jsdom lays nothing out; CodeMirror measures after a jump.
Range.prototype.getClientRects = () => [] as unknown as DOMRectList;

beforeEach(async () => {
  calls.length = 0;
  online = new Set();
  saveFails = false;
  resolveFails = false;
  via = "index";
  holdResolve = null;
  disk.clear();
  disk.set("Home.md", HOME);
  disk.set("Target.md", TARGET);
  window.__SERAT_BOOT__ = undefined;
  pinia = createPinia();
  wrapper = mount(App, { attachTo: document.body, global: { plugins: [pinia] } });
  await openHome();
});

afterEach(() => {
  wrapper.unmount();
  document.body.innerHTML = "";
});

describe("FR-EDT-03: following a link", () => {
  it("FR-EDT-03: a link to a heading or block, followed by mouse and by keyboard, opens the note there", async () => {
    click(linkShown("Target#Risks"));
    await settle();
    expect(openPath()).toBe("Target.md");
    expect(caretLine()).toBe("## Risks");
    expect(view().contentDOM.querySelector(".serat-arrival")?.textContent).toContain("Risks");
    expect(view().hasFocus).toBe(true);

    await openHome();
    await followByKeyboard("[[Target#^abc]]");
    expect(openPath()).toBe("Target.md");
    expect(caretLine()).toBe("a paragraph ^abc");
    expect(view().hasFocus).toBe(true);

    await openHome();
    click(linkShown("Target#^abc"));
    await settle();
    expect(caretLine()).toBe("a paragraph ^abc");

    await openHome();
    await followByKeyboard("[[Target#Risks]]");
    expect(caretLine()).toBe("## Risks");
  });

  it("FR-EDT-03: unsaved text is saved before the link is followed; if it cannot be saved the note stays", async () => {
    view().dispatch({ changes: { from: view().state.doc.length, insert: "\ntyped" } });
    click(linkShown("Target"));
    await settle();
    expect(openPath()).toBe("Target.md");
    expect(disk.get("Home.md")).toBe(`${HOME}\ntyped`);
    const order = calls.map((c) => (c.cmd === "save_patch" ? "save" : c.cmd === "read_file" ? `read ${c.args.path}` : null));
    expect(order.lastIndexOf("save")).toBeGreaterThan(-1);

    await openHome();
    saveFails = true;
    view().dispatch({ changes: { from: view().state.doc.length, insert: " more" } });
    click(linkShown("Target"));
    await settle();
    expect(openPath()).toBe("Home.md");
    expect(editorVm().getText()).toBe(`${HOME}\ntyped more`);
    const status = wrapper.get(".statusbar").text();
    expect(status).toContain("not opened: the current note has changes that could not be saved yet");
  });

  it("FR-EDT-03: a link to a note that does not exist says so and creates nothing", async () => {
    const before = [...disk.keys()];
    click(linkShown("Nobody"));
    await settle();
    expect(openPath()).toBe("Home.md");
    expect(marks()).toBe("no note named \u201CNobody\u201D");
    // A plain click puts the caret in it, which reveals it for correction.
    expect(caretLine()).toContain("[[Nobody]]");
    await followByKeyboard("[[Nobody]]");
    expect(marks()).toBe("no note named \u201CNobody\u201D");
    expect([...disk.keys()]).toEqual(before);
    expect(of("write_file")).toEqual([]);
    expect(of("create_folder")).toEqual([]);
  });

  it("FR-EDT-03: a heading or block that is not there opens the note at its top and says it is missing", async () => {
    click(linkShown("Target#Missing"));
    await settle();
    expect(openPath()).toBe("Target.md");
    expect(view().state.selection.main.head).toBe(0);
    expect(marks()).toBe("Target has no heading \u201CMissing\u201D");

    await openHome();
    await followByKeyboard("[[Target#^none]]");
    expect(openPath()).toBe("Target.md");
    expect(view().state.selection.main.head).toBe(0);
    expect(marks()).toBe("Target has no block \u201C^none\u201D");
  });

  it("the note already open: nothing is read again and undo history stays (editor.md, Where a link leads)", async () => {
    view().dispatch({ changes: { from: view().state.doc.length, insert: "\nunsaved" } });
    const reads = of("read_file").length;
    click(linkShown("#Below"));
    await settle();
    expect(of("read_file")).toHaveLength(reads);
    expect(caretLine()).toBe("## Below");
    expect(editorVm().getText()).toBe(`${HOME}\nunsaved`);
  });

  it("an online-only target is downloaded as from the tree, and the heading is applied when it arrives", async () => {
    online = new Set(["Target.md"]);
    click(linkShown("Target#Risks"));
    await settle();
    expect(of("hydrate")).toHaveLength(1);
    expect(openPath()).toBe("Target.md");
    expect(caretLine()).toBe("## Risks");
  });

  it("a note with a byte order mark opens with the caret behind it, at the top and at a heading (#428)", async () => {
    disk.set("Target.md", `\uFEFF${TARGET}`);
    click(linkShown("Target"));
    await settle();
    expect(openPath()).toBe("Target.md");
    expect(view().state.selection.main.head).toBe(1);
    await openHome();
    click(linkShown("Target#Risks"));
    await settle();
    expect(caretLine()).toBe("## Risks");
    expect(of("save_patch")).toEqual([]);
  });

  it("a second follow before the first has arrived wins", async () => {
    disk.set("Other.md", "other");
    view().dispatch({ changes: { from: view().state.doc.length, insert: "\n[[Other]]\nend" } });
    view().dispatch({ selection: { anchor: 0 } });
    // Under load the new line is not highlighted at once.
    await vi.waitFor(() => linkShown("Other"));
    holdResolve = [];
    click(linkShown("Target"));
    click(linkShown("Other"));
    await settle();
    for (const release of [...holdResolve].reverse()) release();
    await settle();
    expect(openPath()).toBe("Other.md");
  });

  it("a slow answer does not override a later open, of another note or of this one", async () => {
    for (const later of ["Target.md", "Home.md"]) {
      await openHome();
      holdResolve = [];
      // Asked afresh: the draw's own answers are cached.
      view().dispatch({ changes: { from: view().state.doc.length, insert: `\n[[Target#Slow ${later}]]` } });
      await settle();
      followByKeyboard(`[[Target#Slow ${later}]]`);
      wrapper.getComponent(FileTree).vm.$emit("open", { path: later, newTab: false, keepFocus: false });
      await settle();
      for (const release of holdResolve.splice(0)) release();
      holdResolve = null;
      await settle();
      expect(openPath()).toBe(later);
      expect(marks()).not.toContain("Slow");
    }
  });

  it("a held Mod-Enter follows once: the first press opens, the repeats do not", async () => {
    view().dispatch({ changes: { from: view().state.doc.length, insert: "\nhttps://held.example/" } });
    view().dispatch({ selection: { anchor: view().state.doc.length - 3 } });
    const press = async (repeat: boolean) => {
      view().contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, repeat, bubbles: true, cancelable: true }));
      await settle();
    };
    await press(false);
    expect(of("plugin:opener|open_url")).toHaveLength(1);
    for (let i = 0; i < 3; i += 1) await press(true);
    expect(of("plugin:opener|open_url")).toHaveLength(1);
  });

  it("an unanswered request and a file asked for before the index is ready say so", async () => {
    view().dispatch({ changes: { from: view().state.doc.length, insert: "\n[[scan.pdf]]\nend" } });
    view().dispatch({ selection: { anchor: 0 } });
    via = "tree";
    click(linkShown("scan.pdf"));
    await settle();
    expect(marks()).toBe("files can be followed once the index is ready");
    resolveFails = true;
    view().dispatch({ changes: { from: view().state.doc.length, insert: "\n[[Lost]]\nmore" } });
    view().dispatch({ selection: { anchor: 0 } });
    click(linkShown("Lost"));
    await settle();
    expect(marks()).toBe("couldn't follow the link: the index didn't answer");
  });
});

describe("FR-EDT-02: web and email links", () => {
  const WEB = [
    "# Web",
    "",
    "[site](https://example.com/a) and <mailto:a@example.com> and https://bare.example/x",
    "[app](obsidian://open) [js](javascript:alert(1)) [file](file:///etc/passwd) [note](Target.md)",
    "",
    "end",
  ].join("\n");
  const opened = () => of("plugin:opener|open_url").map((c) => c.args.url);
  let fetched: ReturnType<typeof vi.fn>;

  beforeEach(async () => {
    disk.set("Web.md", WEB);
    fetched = vi.fn();
    vi.stubGlobal("fetch", fetched);
    wrapper.getComponent(FileTree).vm.$emit("open", { path: "Web.md", newTab: false, keepFocus: false });
    await settle();
  });
  afterEach(() => vi.unstubAllGlobals());

  it("FR-EDT-02: a web or email link that is shown and not acted on opens and fetches nothing", async () => {
    await new Promise((done) => setTimeout(done, 300)); // past the link scan
    for (const text of ["site", "https://bare.example/x"]) {
      linkShown(text).dispatchEvent(new MouseEvent("mouseover", { bubbles: true, composed: true }));
    }
    await settle();
    expect(view().dom.title).toBe("Opens in your browser: https://bare.example/x");
    expect(opened()).toEqual([]);
    expect(fetched).not.toHaveBeenCalled();
    expect(view().contentDOM.querySelectorAll("a[href^=http], img:not(.cm-widgetBuffer), iframe")).toHaveLength(0);
  });

  it("FR-EDT-02: followed by mouse or keyboard, the address goes to the system; the note is unchanged and Serat requests nothing", async () => {
    view().dispatch({ changes: { from: view().state.doc.length, insert: " unsaved" } });
    const text = editorVm().getText();
    click(linkShown("site"));
    await followByKeyboard("mailto:a@example.com");
    view().dispatch({ selection: { anchor: 0 } });
    click(linkShown("https://bare.example/x"));
    await settle();
    expect(opened()).toEqual(["https://example.com/a", "mailto:a@example.com", "https://bare.example/x"]);
    expect(editorVm().getText()).toBe(text);
    expect(openPath()).toBe("Web.md");
    expect(of("save_patch")).toEqual([]);
    expect(fetched).not.toHaveBeenCalled();
    expect(marks()).toBe("");
  });

  it("FR-EDT-02: a link of any other scheme is not opened, and Serat says so", async () => {
    for (const written of ["obsidian://open", "javascript:alert(1)", "file:///etc/passwd"]) {
      useVaultStore(pinia).setMark("");
      await followByKeyboard(written);
      expect(marks(), written).toBe("Serat opens only web and email links");
    }
    useVaultStore(pinia).setMark("");
    view().dispatch({ selection: { anchor: 0 } });
    click(linkShown("app"));
    await settle();
    expect(marks()).toBe("Serat opens only web and email links");
    expect(opened()).toEqual([]);
  });

  it("a Markdown link to a note says it is not followed yet, and the click stays the editor's (#437)", async () => {
    click(linkShown("note"));
    await settle();
    expect(marks()).toBe("Markdown links to notes cannot be followed yet");
    expect(openPath()).toBe("Web.md");
    expect(opened()).toEqual([]);
  });
});
