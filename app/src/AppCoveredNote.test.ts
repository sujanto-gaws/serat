// command-palette.md, "While something covers the note" (#427; FR-NAV-06, FR-EDT-03, NFR-REL-01, FR-VLT-05): no
// command changes a note that is not on screen.

import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, describe, expect, it, vi } from "vitest";

import { invoke } from "@tauri-apps/api/core";
import type { CommandRegistry } from "@/editor/commands";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => new Promise(() => {})),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));
vi.mock("@/startup", () => ({
  schedulePaintMark: vi.fn(() => new Promise<number | null>(() => {})),
  hydrateBuffer: vi.fn(() => new Promise<void>(() => {})),
}));

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");
const { default: CommandPalette } = await import("@/overlays/CommandPalette.vue");
const { default: FileTree } = await import("@/tree/FileTree.vue");
const { useVaultStore } = await import("@/stores/vault");
const { useHydrationStore } = await import("@/stores/hydration");

enableAutoUnmount(afterEach);
afterEach(() => vi.unstubAllGlobals());

const DOC = "- [ ] task\n\nline [[x]]\n";
let wrapper: VueWrapper;
let store: ReturnType<typeof useVaultStore>;
let hydration: ReturnType<typeof useHydrationStore>;

async function open() {
  window.__SERAT_BOOT__ = { vault: "/v", vault_id: "A", open: null, exit_after_ready: false };
  vi.stubGlobal("requestAnimationFrame", () => 0);
  const pinia = createPinia();
  wrapper = mount(App, { global: { plugins: [pinia] }, attachTo: document.body });
  store = useVaultStore(pinia);
  hydration = useHydrationStore(pinia);
  await flushPromises();
  const editor = wrapper.getComponent(CodeMirrorEditor);
  const vm = editor.vm as unknown as {
    loadNote: (text: string, path: string, hash: string) => Promise<boolean>;
    compareWithDisk: () => Promise<void>;
    getView: () => import("@codemirror/view").EditorView;
  };
  await vm.loadNote(DOC, "a.md", "h0");
  store.setOpenBuffer("a.md", "h0");
  const view = vm.getView();
  view.dispatch({ changes: { from: 0, insert: "x" }, selection: { anchor: 7 }, userEvent: "input.type" });
  return { vm, view, commands: editor.props("commands") as unknown as CommandRegistry };
}

/** The app with the covers up one at a time. */
const COVERS = {
  "the compare view": {
    reason: "Close the compare view first",
    line: "Close the compare view to insert a link.",
    async raise(vm: { compareWithDisk: () => Promise<void> }) {
      vi.mocked(invoke).mockResolvedValueOnce({ path: "a.md", text: "disk\n", hash: "h9" });
      await vm.compareWithDisk();
    },
  },
  "a viewer": {
    reason: "Open a note first",
    line: "Open a note first to insert a link.",
    async raise() {
      wrapper.findComponent(FileTree).vm.$emit("open", { path: "pic.png", newTab: false, keepFocus: false });
    },
  },
  "the online-only pane": {
    reason: "Open a note first",
    line: "Open a note first to insert a link.",
    async raise() {
      hydration.offer("far.md");
    },
  },
};

const press = async (target: EventTarget, key: string, mods: KeyboardEventInit) => {
  target.dispatchEvent(new KeyboardEvent("keydown", { key, ...mods, bubbles: true, cancelable: true, composed: true }));
  await flushPromises();
};

/** The palette's rows as `[name, reason]`, opened and closed again. */
async function paletteRows(): Promise<Map<string, string | null>> {
  await press(window, "k", { ctrlKey: true });
  const rows = wrapper.findAll('[data-testid="command-palette"] [role="option"]').map((row) => {
    const [name, reason] = [row.attributes("aria-label")!, /, unavailable: (.*)$/];
    return [name.split(",")[0], reason.exec(name)?.[1] ?? null] as [string, string | null];
  });
  await press(document.activeElement!, "Escape", {});
  return new Map(rows);
}

/** Every command that works on the editor's view and on nothing else, but *Save now*. */
const ofTheEditor = (commands: CommandRegistry) => commands.list().filter((c) => c.run && !c.exec && c.id !== "editor.save");

describe.each(Object.entries(COVERS))("with %s over the note", (_, cover) => {
  async function covered() {
    const opened = await open();
    await cover.raise(opened.vm);
    await flushPromises();
    return opened;
  }

  it("the palette greys every editor command and Insert link, and nothing else for the cover", async () => {
    const { commands } = await covered();
    const rows = await paletteRows();
    const editors = ofTheEditor(commands);
    expect(editors.length).toBeGreaterThan(40);
    for (const command of [...editors, commands.get("tree.insertLink")!]) expect(rows.get(command.name), command.id).toBe(cover.reason);
    const stopped = new Set([...editors.map((c) => c.name), commands.get("tree.insertLink")!.name]);
    // With a viewer or the online-only pane the warning bar is gone with the note; the compare view leaves it in sight.
    const warnings = commands.get("note.type-warnings")!.name;
    expect(rows.get(warnings)).toBe(cover.reason === "Open a note first" ? cover.reason : null);
    stopped.add(warnings);
    for (const [name, reason] of rows) if (!stopped.has(name)) expect(reason, name).not.toBe(cover.reason);
    expect(rows.get("Save now")).toBeNull();
    expect(rows.get("Focus editor pane")).toBeNull();
  });

  it("no command chosen or pressed changes the note", async () => {
    const { view, commands } = await covered();
    const before = view.state.doc.toString();
    // Run as the host runs a row, as if the cover had come after the palette was drawn.
    for (const command of ofTheEditor(commands)) {
      await press(window, "k", { ctrlKey: true });
      wrapper.getComponent(CommandPalette).vm.$emit("run", command.id);
      await flushPromises();
      expect(view.state.doc.toString(), command.id).toBe(before);
    }
    for (const target of [window, wrapper.get("main.workspace").element]) {
      for (const [key, mods] of [["z", { ctrlKey: true }], ["y", { ctrlKey: true }], ["Enter", { ctrlKey: true }], ["Enter", {}], ["Backspace", {}], ["/", { ctrlKey: true }], ["L", { ctrlKey: true, shiftKey: true }]] as const) {
        await press(target, key, mods);
      }
    }
    expect(view.state.doc.toString()).toBe(before);
  }, 30_000); // the palette is opened once for each command

  it("Insert link from the tree inserts nothing, leaves focus there and says why on the strip", async () => {
    const { view } = await covered();
    const before = view.state.doc.toString();
    const tree = wrapper.findComponent(FileTree);
    const inTree = document.createElement("button");
    document.getElementById("pane-tree")!.append(inTree);
    inTree.focus();
    tree.vm.$emit("insert-link", { path: "b.md", note: true });
    await flushPromises();
    expect(view.state.doc.toString()).toBe(before);
    expect(document.activeElement).toBe(inTree);
    expect(wrapper.get(".marks").text()).toContain(cover.line);
    expect((tree.props("insertBlocked") as () => string | null)()).toBe(cover.reason);
    inTree.remove();
  });
});

it("under a viewer the browser's undo is kept from the editor, and not from a field in the editor column", async () => {
  const { vm } = await open();
  await COVERS["a viewer"].raise();
  await flushPromises();
  const field = document.createElement("input");
  wrapper.get(".editor-column").element.append(field);
  const view = vm.getView();
  const before = view.state.doc.toString();
  const stopped = (target: EventTarget) => {
    const event = new InputEvent("beforeinput", { inputType: "historyUndo", bubbles: true, cancelable: true, composed: true });
    target.dispatchEvent(event);
    return event.defaultPrevented;
  };
  stopped(view.contentDOM); // the editor's own history handler prevents the default too: the text is the proof
  expect(view.state.doc.toString()).toBe(before);
  expect(stopped(field)).toBe(false);
  field.remove();
});

it("without a cover the editor's commands and Insert link are as before", async () => {
  const { view, commands } = await open();
  const rows = await paletteRows();
  for (const command of ofTheEditor(commands)) expect(rows.get(command.name), command.id).not.toBe("Close the compare view first");
  expect(rows.get("Undo")).toBeNull();
  const tree = wrapper.findComponent(FileTree);
  expect((tree.props("insertBlocked") as () => string | null)()).toBeNull();
  indexAnswers();
  tree.vm.$emit("insert-link", { path: "b.md", note: true });
  await flushPromises();
  expect(view.state.doc.toString()).toContain("[[b]]");
});

/** `resolve_links` answers that each target names `target.md`, once `release` lets it. */
function indexAnswers(release: Promise<void> = Promise.resolve()) {
  vi.mocked(invoke).mockImplementation(async (command, payload) => {
    if (command !== "resolve_links") return new Promise(() => {});
    await release;
    const { targets } = (payload as { args: { targets: string[] } }).args;
    return targets.map((target) => ({ target, path: `${target}.md`, subpath_found: null, via: "index" }));
  });
}

describe("#436: Insert link waits for the index", () => {
  it("writes nothing when a viewer has come over the note by then", async () => {
    const { view } = await open();
    let release = () => {};
    indexAnswers(new Promise((done) => (release = done)));
    wrapper.findComponent(FileTree).vm.$emit("insert-link", { path: "b.md", note: true });
    await flushPromises();
    await COVERS["a viewer"].raise();
    await flushPromises();
    release();
    await flushPromises();
    expect(view.state.doc.toString()).not.toContain("[[b]]");
  });

  it("a file that cannot be linked leaves the note alone and says why", async () => {
    const { view } = await open();
    const before = view.state.doc.toString();
    wrapper.findComponent(FileTree).vm.$emit("insert-link", { path: "C# notes.md", note: true });
    await flushPromises();
    expect(view.state.doc.toString()).toBe(before);
    expect(wrapper.get(".marks").text()).toContain("\u201CC# notes\u201D cannot be linked: # in the name.");
  });

  it("a row dropped on the note does what Insert link does", async () => {
    const { view } = await open();
    indexAnswers();
    vi.spyOn(view, "posAtCoords").mockReturnValue(0 as never);
    const data = new Map([["application/x-serat-file", JSON.stringify({ path: "b.md", note: true })], ["text/plain", "[[b]]"]]);
    const drop = new MouseEvent("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: { getData: (type: string) => data.get(type) ?? "", files: [] } });
    view.contentDOM.dispatchEvent(drop);
    await flushPromises();
    expect(drop.defaultPrevented).toBe(true);
    expect(view.state.doc.toString().startsWith("[[b]]")).toBe(true);
    expect(view.state.doc.toString().split("[[b]]")).toHaveLength(2);
  });
});
