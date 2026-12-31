// A search hit opens where it is (FR-NAV-08, FR-BIN-06; architecture.md §4.5 "Ruling (task #363)"),
// from the panel's row through the App to the editor, the PDF viewer or the "can't be previewed" pane.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { HitLocation } from "@/ipc/generated/HitLocation";
import type { Locator } from "@/ipc/generated/Locator";
import type { SearchHit } from "@/ipc/generated/SearchHit";

const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
const notLocal = new Set<string>();
let results: SearchHit[] = [];
let pending: { path: string; resolve: (v: unknown) => void; reject: (e: unknown) => void } | null = null;
let pages = 10;
/** What `read_file` answers for a path that is not the plain note. */
const texts = new Map<string, string>();
const rendered: number[] = [];
let loads = 0;
let missing = false;
/** Holds the next `read_file` of a path (or the next `save_patch`) until released. */
let holdRead: string | null = null;
let releaseRead: () => void = () => {};
let holdSave = false;
let releaseSave: () => void = () => {};
const DOCX = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const NOTE = "# Title\n\nfirst paragraph\n\nthe indemnity paragraph\n";

vi.mock("@/viewers/pdfEngine", () => ({
  loadPdf: vi.fn(async () => {
    loads += 1;
    return {
      numPages: pages,
      pageSize: async () => ({ width: 600, height: 800 }),
      render: async (n: number) => void rendered.push(n),
      destroy: () => undefined,
    };
  }),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push({ cmd, args });
    const path = args.path as string;
    switch (cmd) {
      case "search":
        return Promise.resolve({ kind: "ready", value: { kind: "hits", items: results } });
      case "read_file":
        if (notLocal.has(path)) return Promise.reject({ kind: "not_local", path });
        if (holdRead === path) {
          holdRead = null;
          return new Promise((resolve) => (releaseRead = () => resolve({ path, text: NOTE, hash: "h" })));
        }
        return Promise.resolve({ path, text: texts.get(path) ?? NOTE, hash: "h" });
      case "save_patch":
        return new Promise((resolve) => {
          const done = () => resolve({ hash: "h2", mtime_ms: 1, bytes: 10 });
          if (holdSave) releaseSave = done;
          else done();
        });
      case "asset_info":
        if (missing) return Promise.reject({ kind: "not_found", path });
        return Promise.resolve({
          path,
          mime: path.endsWith(".pdf") ? "application/pdf" : "text/csv",
          bytes: 2048,
          viewable: path.endsWith(".pdf"),
          sidecar_path: null,
          ...(notLocal.has(path) ? { local: false } : {}),
        });
      case "hydrate":
        return new Promise((resolve, reject) => (pending = { path, resolve, reject }));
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

let wrapper: VueWrapper;
const of = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const editor = () =>
  wrapper.findComponent(CodeMirrorEditor).vm as unknown as {
    getText(): string;
    getView(): { state: { selection: { main: { head: number } } } };
  };
const caret = () => editor().getView().state.selection.main.head;
const pageField = () => (find("pdf-page").element as HTMLInputElement).value;
const mark = () => wrapper.find("footer").text();

const inAsset = (path: string, locator: Locator | null, extra: Partial<SearchHit> = {}, id = 1): SearchHit => ({
  path,
  title: null,
  kind: "asset",
  mime: "application/octet-stream",
  sidecar_path: null,
  location: { kind: "asset", block_id: id, heading_path: null, locator },
  changed_since_indexed: false,
  snippet: "the \u0002indemnity\u0003",
  ...extra,
});
const noteAt: HitLocation = {
  kind: "note",
  block_id: 7,
  ord: 2,
  byte_start: NOTE.indexOf("the indemnity"),
  byte_end: NOTE.length - 1,
  heading_path: null,
  note_hash: "h",
};
const page = (n: number): Locator => ({ kind: "page", page: n });

async function start(): Promise<void> {
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open: null, exit_after_ready: false } as never;
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await flushPromises();
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "F", code: "KeyF", ctrlKey: true, shiftKey: true }));
  await flushPromises();
}
async function search(items: SearchHit[]): Promise<void> {
  results = items;
  const input = find("search-input");
  await input.setValue(`indemnity ${of("search").length}`);
  await input.trigger("keydown", { key: "Enter" });
  await flushPromises();
}
const rows = () => wrapper.findAll(".serat-hit");
async function open(index = 0): Promise<void> {
  await rows()[index].trigger("click");
  for (let i = 0; i < 3; i += 1) await flushPromises();
}
async function arrive(): Promise<void> {
  notLocal.delete(pending!.path);
  pending!.resolve({ size: 2048 });
  for (let i = 0; i < 3; i += 1) await flushPromises();
}

beforeEach(() => {
  calls.length = 0;
  texts.clear();
  notLocal.clear();
  rendered.length = 0;
  pages = 10;
  loads = 0;
  pending = null;
  missing = false;
  holdRead = null;
  holdSave = false;
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe("App: opening a search hit", () => {
  it("opens a PDF at the hit's page, and moves focus to the viewer", async () => {
    await start();
    await search([inAsset("d/c.pdf", page(4))]);
    await open();
    expect(pageField()).toBe("4");
    expect(rendered.at(-1)).toBe(4);
    expect(of("read_file")).toHaveLength(0);
    expect(document.activeElement).toBe(find("viewer-host").element);
  });

  it("changes the page of the PDF already open, without loading it again; the same hit lands again", async () => {
    await start();
    await search([inAsset("d/c.pdf", page(4), {}, 1), inAsset("d/c.pdf", page(8), {}, 2)]);
    await open(0);
    await open(1);
    expect(pageField()).toBe("8");
    await find("pdf-prev").trigger("click");
    await open(1);
    expect(pageField()).toBe("8");
    expect(loads).toBe(1);
  });

  it("shows the last page when the file is now shorter, both on load and when already open", async () => {
    pages = 3;
    await start();
    await search([inAsset("d/c.pdf", page(9), {}, 1), inAsset("d/c.pdf", page(2), {}, 2)]);
    await open(0);
    expect(pageField()).toBe("3");
    await open(1);
    await open(0);
    expect(pageField()).toBe("3");
  });

  it("opens at the start when the locator could not be read", async () => {
    await start();
    await search([inAsset("d/c.pdf", page(4), {}, 1), inAsset("d/c.pdf", null, {}, 2)]);
    await open(0);
    await open(1);
    expect(pageField()).toBe("1");
  });

  it("downloads an online-only PDF first, then shows the page", async () => {
    notLocal.add("d/c.pdf");
    await start();
    await search([inAsset("d/c.pdf", page(5))]);
    await open();
    expect(of("hydrate").map((c) => c.args)).toEqual([{ path: "d/c.pdf" }]);
    expect(find("pdf-viewer").exists()).toBe(false);
    await arrive();
    expect(pageField()).toBe("5");
  });

  it("lands on the page of the last hit chosen while the download runs", async () => {
    notLocal.add("d/c.pdf");
    await start();
    await search([inAsset("d/c.pdf", page(5), {}, 1), inAsset("d/c.pdf", page(7), {}, 2)]);
    await open(0);
    await open(1);
    expect(of("hydrate")).toHaveLength(1);
    await arrive();
    expect(pageField()).toBe("7");
  });

  it("says the same on the status strip when the file was not checked", async () => {
    await start();
    await search([inAsset("d/c.pdf", page(2), { changed_since_indexed: undefined })]);
    await open();
    expect(mark()).toContain("approximate location — this file may have changed since it was indexed");
  });

  it("says the place is approximate on the status strip when the file has changed", async () => {
    await start();
    await search([inAsset("d/c.pdf", page(2), { changed_since_indexed: true })]);
    await open();
    expect(mark()).toContain("approximate location — this file may have changed since it was indexed");
  });

  const cases: Array<[Locator, string]> = [
    [{ kind: "slide", slide: 3 }, "Slide 3"],
    [{ kind: "cells", sheet: "Q3", range: "A1:D50" }, "Sheet “Q3”, cells A1:D50"],
    [{ kind: "cells", sheet: null, range: "A1:D50" }, "Cells A1:D50"],
    [{ kind: "section", section: 2 }, "Part 2"],
  ];
  it.each(cases)("a format with no viewer names the place and never opens in the editor: %o", async (locator, words) => {
    await start();
    await search([inAsset("d/data.csv", locator)]);
    await open();
    expect(find("viewer-hit-place").text()).toBe(`Match in: ${words}`);
    expect(find("viewer-unsupported").text()).toContain("This file type can't be previewed.");
    expect(find("viewer-host").attributes("aria-label")).toBe(`data.csv, match in ${words}`);
    expect(document.activeElement).toBe(find("viewer-host").element);
    expect(of("read_file")).toHaveLength(0);
  });

  it("downloads nothing for an online-only file it cannot show, and never reads it into the editor", async () => {
    notLocal.add("d/data.csv");
    await start();
    await search([inAsset("d/data.csv", { kind: "section", section: 1 })]);
    await open();
    expect(find("viewer-hit-place").text()).toBe("Match in: Part 1");
    expect(of("hydrate")).toHaveLength(0);
    expect(of("read_file")).toHaveLength(0);
  });

  it("a property-only hit on an asset with no viewer does not open it in the editor", async () => {
    await start();
    await search([inAsset("d/data.csv", null, { location: null, snippet: null })]);
    await open();
    expect(find("viewer-unsupported").exists()).toBe(true);
    expect(find("viewer-hit-place").exists()).toBe(false);
    expect(of("read_file")).toHaveLength(0);
  });

  it("opens a sidecar hit's sidecar at the block, not the asset", async () => {
    await start();
    await search([inAsset("d/c.pdf", null, { location: noteAt, sidecar_path: "d/c.pdf.md" })]);
    await open();
    expect(of("read_file").map((c) => c.args.path)).toEqual(["d/c.pdf.md"]);
    expect(caret()).toBe(NOTE.indexOf("the indemnity"));
    expect(find("viewer-host").exists()).toBe(false);
  });

  it("opens a note hit in the editor at the block, as before", async () => {
    await start();
    await search([inAsset("n.md", null, { kind: "note", location: noteAt })]);
    expect(find("hit-place").exists()).toBe(false);
    await open();
    expect(of("read_file").map((c) => c.args.path)).toEqual(["n.md"]);
    expect(editor().getText()).toBe(NOTE);
    expect(caret()).toBe(NOTE.indexOf("the indemnity"));
  });

  const settle = async () => {
    for (let i = 0; i < 4; i += 1) await flushPromises();
  };
  const noteHit = (path: string): SearchHit => inAsset(path, null, { kind: "note", location: noteAt });
  const csvHit = inAsset("d/data.csv", { kind: "cells", sheet: null, range: "A1:B2" });

  it.each([["d/c.pdf", page(8)] as const, ["d/data.csv", { kind: "slide", slide: 1 } as const] as const])(
    "a note that is read late does not take over a later hit in %s",
    async (path, locator) => {
      await start();
      await search([noteHit("n.md"), inAsset(path, locator, {}, 2)]);
      holdRead = "n.md";
      await open(0);
      await open(1);
      releaseRead();
      await settle();
      expect(find("viewer-host").exists()).toBe(true);
      expect(editor().getText()).toBe("");
      expect(document.activeElement).toBe(find("viewer-host").element);
    },
  );

  it("of two notes read out of order, the one chosen last is the one open", async () => {
    await start();
    await search([noteHit("slow.md"), noteHit("fast.md")]);
    holdRead = "slow.md";
    await open(0);
    await open(1);
    releaseRead();
    await settle();
    expect(of("note_opened").map((c) => c.args.path)).toEqual(["fast.md"]);
  });

  it("a later asset hit keeps the pane while the note before it is still being saved, and nothing is lost", async () => {
    await start();
    await search([noteHit("a.md"), noteHit("b.md"), csvHit]);
    await open(0);
    const view = editor().getView() as unknown as { dispatch(spec: object): void };
    view.dispatch({ changes: { from: 0, insert: "edited " } });
    holdSave = true;
    await open(1); // b.md is read, and its load waits for a.md to be saved
    await open(2);
    releaseSave();
    await settle();
    expect(of("save_patch").map((c) => c.args.path)).toEqual(["a.md"]);
    expect(find("viewer-host").exists()).toBe(true);
    // The viewer ended the wait for b.md (#441): the editor still holds a.md, and b.md loads when chosen again.
    expect(of("note_opened").map((c) => c.args.path)).toEqual(["a.md"]);
    expect(editor().getText()).toBe(`edited ${NOTE}`);
    await open(1);
    await settle();
    expect(find("viewer-host").exists()).toBe(false);
    expect(of("note_opened").map((c) => c.args.path)).toEqual(["a.md", "b.md"]);
  });

  it("does not report a failed save when a later note supersedes the one still loading", async () => {
    await start();
    await search([noteHit("a.md"), noteHit("b.md"), noteHit("c.md")]);
    await open(0);
    (editor().getView() as unknown as { dispatch(spec: object): void }).dispatch({ changes: { from: 0, insert: "edited " } });
    holdSave = true;
    await open(1);
    await open(2);
    releaseSave();
    await settle();
    // The last choice counts (#441): b.md is never installed on the way to c.md.
    expect(of("note_opened").map((c) => c.args.path)).toEqual(["a.md", "c.md"]);
    expect(mark()).not.toContain("not opened");
  });

  it("keeps unsaved text when a hit returns to the open note from the viewer, and takes its mark down after", async () => {
    await start();
    await search([noteHit("a.md"), csvHit]);
    await open(0);
    await settle();
    expect(editor().getText()).toBe(NOTE);
    const view = editor().getView() as unknown as { dispatch(spec: object): void };
    view.dispatch({ changes: { from: 0, insert: "edited " } });
    holdSave = true; // the save that leaving the editor starts has not landed: the buffer stays unsaved
    await open(1);
    const reads = of("read_file").length;
    await open(0); // nothing is read over unsaved text: the place is by position, and said so
    await settle();
    expect(editor().getText()).toBe(`edited ${NOTE}`);
    expect(of("read_file")).toHaveLength(reads);
    expect(mark()).toContain("approximate location \u2014 this note has changed since it was indexed");
    await open(1);
    expect(mark()).not.toContain("approximate location");
    releaseSave();
    await settle();
  });

  it("takes the approximate message off the status strip at the next exact hit", async () => {
    await start();
    await search([inAsset("d/c.pdf", page(2), { changed_since_indexed: true }), inAsset("d/c.pdf", page(3), {}, 2), noteHit("n.md")]);
    await open(0);
    await open(1);
    expect(mark()).not.toContain("approximate location");
    await open(0);
    await open(2);
    expect(mark()).not.toContain("approximate location");
  });

  it("an asset row with a note location and no sidecar does not open the editor", async () => {
    await start();
    await search([inAsset("d/data.csv", null, { location: noteAt })]);
    await open();
    expect(of("read_file")).toHaveLength(0);
    expect(find("viewer-unsupported").exists()).toBe(true);
  });

  it("tries a missing file again when its hit is clicked again", async () => {
    await start();
    await search([inAsset("d/c.pdf", page(4))]);
    missing = true;
    await open();
    expect(find("viewer-missing").exists()).toBe(true);
    missing = false;
    await open();
    expect(pageField()).toBe("4");
  });

  it("moves focus to the viewer for a property-only hit", async () => {
    await start();
    await search([inAsset("d/data.csv", null, { location: null, snippet: null })]);
    await open();
    expect(document.activeElement).toBe(find("viewer-host").element);
  });

  it("says an unreadable place without 'Match in', in the pane and its name", async () => {
    await start();
    await search([inAsset("d/data.csv", null)]);
    await open();
    expect(find("viewer-hit-place").text()).toBe("Place in the file not known");
    expect(find("viewer-host").attributes("aria-label")).toBe("data.csv, place in the file not known");
  });

  it("escapes bidi controls in the pane's file name", async () => {
    await start();
    await search([inAsset("d/inv\u202Excod.csv", { kind: "section", section: 1 })]);
    await open();
    expect(find("viewer-name").text()).toBe("inv⟨U+202E⟩xcod.csv");
    expect(find("viewer-host").attributes("aria-label")).toBe("inv⟨U+202E⟩xcod.csv, match in Part 1");
  });

  it("offers Download for an online-only file with no viewer, and returns to the same hit", async () => {
    notLocal.add("d/a.docx");
    await start();
    await search([inAsset("d/a.docx", { kind: "section", section: 0 }, { mime: DOCX })]);
    await open();
    expect(find("viewer-online-only").text()).toBe("Stored online only");
    expect(find("viewer-download").element.tagName).toBe("BUTTON");
    expect(find("viewer-download").attributes("tabindex")).toBeUndefined();
    expect(of("hydrate")).toHaveLength(0);
    await find("viewer-download").trigger("click");
    await settle();
    expect(of("hydrate").map((c) => c.args)).toEqual([{ path: "d/a.docx" }]);
    await arrive();
    expect(find("viewer-hit-place").text()).toBe("Match in: Before the first heading");
    expect(find("viewer-download").exists()).toBe(false);
    expect(of("read_file")).toHaveLength(0);
  });

  it("returns to the same hit after Cancel and then Download", async () => {
    notLocal.add("d/data.csv");
    await start();
    await search([csvHit]);
    await open();
    await find("viewer-download").trigger("click");
    await settle();
    const cancelled = pending!;
    await find("online-only-cancel").trigger("click");
    cancelled.reject({ kind: "not_local", path: "d/data.csv" });
    await settle();
    await find("online-only-download").trigger("click");
    await settle();
    await arrive();
    expect(find("viewer-hit-place").text()).toBe("Match in: Cells A1:B2");
    expect(of("read_file")).toHaveLength(0);
  });

  it("Download from the pane does not reach the editor while a later note is still being read", async () => {
    notLocal.add("d/data.csv");
    await start();
    await search([csvHit, noteHit("n.md")]);
    await open(0);
    holdRead = "n.md";
    await open(1);
    await find("viewer-download").trigger("click");
    await settle();
    await arrive();
    releaseRead();
    await settle();
    expect(find("viewer-hit-place").text()).toBe("Match in: Cells A1:B2");
    expect(of("read_file").map((c) => c.args.path)).toEqual(["n.md"]);
  });
});

// A hit in the property values (#380; FR-NAV-02, US-03; architecture.md, "Ruling (task #380)").
describe("App: a hit in the properties", () => {
  const PROPS = "---\ndue: soon\nowner: x\n---\n\nbody one\n\nbody two\n";
  const inProperties = (extra: Partial<SearchHit> = {}): SearchHit => ({
    path: "n.md",
    title: null,
    kind: "note",
    mime: null,
    sidecar_path: null,
    // `ord` and the byte range point into the body, and the hash is stale: none of them is used.
    location: { ...noteAt, ord: 3, byte_start: 40, byte_end: 48, note_hash: "old", in_properties: true },
    changed_since_indexed: true,
    snippet: "\u0002soon\u0003",
    ...extra,
  });
  const APPROXIMATE = /approximate/;

  it("says Properties where a heading would stand, and that a changed note has changed, not that the place is approximate", async () => {
    await start();
    await search([inProperties()]);
    expect(find("hit-place").text()).toBe("Properties");
    expect(find("hit-approximate").text()).toBe("this note has changed since it was indexed");
    expect(rows()[0].attributes("aria-label")).toBe("n, Properties: soon, this note has changed since it was indexed");
  });

  it("says nothing about change for a note that has not changed", async () => {
    await start();
    await search([inProperties({ changed_since_indexed: false })]);
    expect(find("hit-approximate").exists()).toBe(false);
    expect(rows()[0].attributes("aria-label")).toBe("n, Properties: soon");
  });

  it("says both for a sidecar's properties", async () => {
    await start();
    await search([inProperties({ path: "a.pdf", kind: "asset", mime: "application/pdf", sidecar_path: "a.pdf.md" })]);
    expect(find("hit-place").text()).toBe("Metadata note \u00b7 Properties");
  });

  it.each([
    ["LF", PROPS],
    ["CRLF", PROPS.replaceAll("\n", "\r\n")],
  ])("opens at the first property line, also when the note has changed since (%s)", async (_ends, text) => {
    texts.set("n.md", text);
    await start();
    await search([inProperties()]);
    await open();
    expect(caret()).toBe(4); // after "---" and its line end
    expect(mark()).not.toMatch(APPROXIMATE);
  });

  it("does the same in the note that is already open", async () => {
    texts.set("n.md", PROPS);
    await start();
    await search([inProperties(), inProperties({ location: { ...noteAt, note_hash: "h" }, snippet: "body" })]);
    await open(1);
    expect(caret()).not.toBe(4);
    await open(0);
    expect(caret()).toBe(4);
    expect(of("read_file").length).toBeGreaterThan(0);
  });

  it("opens at the first property line of a note that starts with a byte order mark", async () => {
    texts.set("n.md", `\uFEFF${PROPS}`);
    await start();
    await search([inProperties()]);
    await open();
    expect(editor().getText().slice(caret()).startsWith("due: soon")).toBe(true);
  });

  it.each([
    ["is never closed", "---\ndue: soon\n\nbody\n"],
    ["is closed by dots", "---\ndue: soon\n...\nbody\n"],
    ["is closed with a blank after it", "---\ndue: soon\n--- \nbody\n"],
    ["is empty, so that nothing closes it", "---\n---\nbody\n"],
  ])("opens at the top when the block %s: the parser reads no properties there", async (_how, text) => {
    texts.set("n.md", text);
    await start();
    await search([inProperties()]);
    await open();
    expect(caret()).toBe(0);
  });

  it("takes a closing line that ends the file", async () => {
    texts.set("n.md", "---\ndue: soon\n---");
    await start();
    await search([inProperties()]);
    await open();
    expect(caret()).toBe(4);
  });

  it("opens at the top of a note whose properties are gone", async () => {
    await start();
    await search([inProperties()]);
    await open();
    expect(caret()).toBe(0);
    expect(mark()).not.toMatch(APPROXIMATE);
  });
});
