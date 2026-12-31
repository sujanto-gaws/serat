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
let pending: { path: string; resolve: (v: unknown) => void } | null = null;
let pages = 10;
const rendered: number[] = [];
let loads = 0;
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
        return Promise.resolve({ path, text: NOTE, hash: "h" });
      case "asset_info":
        return Promise.resolve({
          path,
          mime: path.endsWith(".pdf") ? "application/pdf" : "text/csv",
          bytes: 2048,
          viewable: path.endsWith(".pdf"),
          sidecar_path: null,
          ...(notLocal.has(path) ? { local: false } : {}),
        });
      case "hydrate":
        return new Promise((resolve) => (pending = { path, resolve }));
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
  notLocal.clear();
  rendered.length = 0;
  pages = 10;
  loads = 0;
  pending = null;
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

  it("says the place is approximate on the status strip when the file has changed", async () => {
    await start();
    await search([inAsset("d/c.pdf", page(2), { changed_since_indexed: true })]);
    await open();
    expect(mark()).toContain("approximate location — this file has changed since it was indexed");
  });

  const cases: Array<[Locator, string]> = [
    [{ kind: "slide", slide: 3 }, "Slide 3"],
    [{ kind: "cells", sheet: "Q3", range: "A1:D50" }, "Sheet “Q3”, cells A1:D50"],
    [{ kind: "cells", sheet: null, range: "A1:D50" }, "Cells A1:D50"],
    [{ kind: "section", section: 2 }, "Section 2"],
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
    expect(find("viewer-hit-place").text()).toBe("Match in: Section 1");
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
});
