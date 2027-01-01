// Pictures written `![alt](address)`, in the live preview and the split preview (task #459; FR-EDT-02, FR-EDT-10,
// NFR-SEC-01, NFR-USE-02, US-02). The addresses are the list shared with the index's test
// (bench/compat/corpus/markdown-images.json); the lookup is a mock that answers what the list says it finds.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

/** The files that are stored online only, and what `asset_info` was asked. */
const online = new Set<string>();
const infos: Array<{ path: string; hydrate?: boolean }> = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: { args?: { path: string; hydrate?: boolean } } = {}) => {
    if (cmd !== "asset_info") return new Promise(() => {});
    const { path } = raw.args!;
    infos.push(raw.args!);
    return Promise.resolve({ path, mime: "image/png", bytes: 5, viewable: true, sidecar_path: null, local: !online.has(path) });
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));

Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;

interface Case {
  note?: string;
  written: string;
  address: string;
  files: string[];
  finds: string | null;
  mark: "web" | "other" | "not-loaded" | null;
}
const LIST = JSON.parse(readFileSync(resolve(__dirname, "../../../bench/compat/corpus/markdown-images.json"), "utf8")) as {
  note: string;
  cases: Case[];
};

const MARKS = { web: "[web image, never downloaded: ", other: "[image not shown, not a file of this vault: ", "not-loaded": "[image not loaded" };

let wrapper: VueWrapper | null = null;
let sent: Array<{ targets: string[]; addresses?: string[] }> = [];

beforeEach(() => {
  vi.useFakeTimers();
  sent = [];
  tree = false;
  online.clear();
  infos.length = 0;
});
afterEach(() => {
  wrapper?.unmount();
  wrapper = null;
  vi.useRealTimers();
  document.body.innerHTML = "";
});

const settle = async (): Promise<void> => {
  for (let i = 0; i < 4; i += 1) {
    await vi.advanceTimersByTimeAsync(300);
    await flushPromises();
  }
};

/** The index is not ready: a miss is answered from the file tree, which knows notes only. */
let tree = false;
const via = (path: string | null): "tree" | "index" => (tree && path === null ? "tree" : "index");

/** Opens `text` as `note`, with a lookup that answers an address from `found` and a wikilink's target from `named`. */
async function open(text: string, note: string, found: Record<string, string | null>, livePreview: boolean, named: Record<string, string> = {}) {
  const pinia = createPinia();
  setActivePinia(pinia);
  let changed: () => void = () => undefined;
  const linkIpc = {
    resolveLinks: vi.fn(async (args: { targets: string[]; addresses?: string[] }) => {
      sent.push(args);
      return [
        ...args.targets.map((target) => ({ target, path: named[target] ?? null, subpath_found: null, via: via(named[target] ?? null) })),
        ...(args.addresses ?? []).map((address) => ({ target: address, path: found[address] ?? null, subpath_found: null, via: via(found[address] ?? null) })),
      ].slice(0, 1000);
    }),
    onIndexChanged: vi.fn(async (handler: () => void) => {
      changed = handler;
      return () => undefined;
    }),
    onIndexStatus: vi.fn(async () => () => undefined),
  } as unknown as LinkIpcAdapter;
  const ipc = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    onExternalChange: vi.fn(async () => () => undefined),
    onClosing: vi.fn(async () => () => undefined),
    onClosingCancelled: vi.fn(async () => () => undefined),
  } as unknown as EditorIpcAdapter;
  wrapper = mount(CodeMirrorEditor, { props: { ipc, linkIpc, livePreview }, global: { plugins: [pinia] }, attachTo: document.body });
  const api = wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean> };
  await api.loadNote(text, note, "h");
  await settle();
  const host = [...(wrapper.element as HTMLElement).querySelectorAll("*")].find((el) => el.shadowRoot);
  const pane = (livePreview ? host?.shadowRoot?.querySelector<HTMLElement>(".cm-content") : (wrapper.element as HTMLElement).querySelector<HTMLElement>(".serat-preview"))!;
  expect(pane).not.toBeNull();
  // The split preview imports its Markdown reader when first used, which the fake clock does not wait for.
  if (!livePreview) {
    await vi.waitFor(() => expect(pane.firstElementChild).not.toBeNull(), { timeout: 10_000 });
    await settle();
  }
  return { pane, changed: () => changed() };
}

const sources = (pane: Element) => [...pane.querySelectorAll("img:not(.cm-widgetBuffer)")].map((img) => img.getAttribute("src"));
const marks = (pane: Element) => [...pane.querySelectorAll(".serat-embed-placeholder")].map((mark) => mark.textContent ?? "");
const asked = () => sent.flatMap((call) => call.addresses ?? []);
const url = (path: string) => `serat-asset://localhost/${path.split("/").map(encodeURIComponent).join("/")}`;

for (const [view, livePreview] of [["live preview", true], ["split preview", false]] as const) {
  describe(`the shared list, ${view}`, () => {
    it.each(LIST.cases.map((c) => [`${c.note ?? LIST.note} ${JSON.stringify(c.written).slice(0, 80)}`, c] as const))("%s", async (_name, c) => {
      const { pane } = await open(`top\n\n![a](${c.written})\n`, c.note ?? LIST.note, { [c.address]: c.finds }, livePreview);
      if (c.mark === null) {
        expect(sources(pane)).toEqual([url(c.finds!)]);
        expect(marks(pane)).toEqual([]);
        expect(pane.querySelector("img:not(.cm-widgetBuffer)")!.getAttribute("alt")).toBe("a");
      } else {
        expect(sources(pane)).toEqual([]);
        expect(marks(pane)).toHaveLength(1);
        expect(marks(pane)[0]!.startsWith(MARKS[c.mark])).toBe(true);
      }
      // What is outside, or names nothing, is not sent; nor is an address read as anything else than written.
      const outside = c.mark === "web" || c.mark === "other" || c.address === "" || new TextEncoder().encode(c.address).length > 4096;
      expect([...new Set(asked())]).toEqual(outside ? [] : [c.address]);
    });
  });
}

describe.each([["live preview", true], ["split preview", false]] as const)("pictures, %s", (_view, livePreview) => {
  const draw = (line: string, found: Record<string, string | null> = {}) => open(`top\n\n${line}\n`, "a.md", found, livePreview);

  it("before the index has answered: plain text and no mark, then the picture or the mark (editor.md, \"Before the answer\")", async () => {
    tree = true;
    const found: Record<string, string | null> = {};
    const named: Record<string, string> = {};
    const line = "one ![a](late.png) two ![](sub/gone.png) three ![[w.png|the alias]] four ![[x.png|40]] five ![b](https://x.org/p.png) ![]()";
    const { pane, changed } = await open(`top\n\n${line}\n`, "a.md", found, livePreview, named);
    // What is outside, and an empty address, are marked at once.
    expect(marks(pane)).toEqual(["[web image, never downloaded: b]", "[image not loaded]"]);
    expect(sources(pane)).toEqual([]);
    for (const text of ["one a two", "two sub/gone.png three", "three the alias four", "four x.png five"]) expect(pane.textContent).toContain(text);

    // The index answers: one of each spelling is there, one of each is not.
    tree = false;
    found["late.png"] = "late.png";
    named["x.png"] = "x.png";
    changed();
    await settle();
    expect(sources(pane)).toEqual([url("late.png"), url("x.png")]);
    expect(marks(pane)).toEqual([
      "[image not loaded: sub/gone.png]",
      "[image not loaded: w.png]",
      "[web image, never downloaded: b]",
      "[image not loaded]",
    ]);
  });

  it("without alt text the alt is the found file's name, and the mark shows the address", async () => {
    const { pane } = await draw("![](sub/p.png) ![](sub/gone.png) ![]()", { "sub/p.png": "x/sub/p.png" });
    expect(pane.querySelector("img:not(.cm-widgetBuffer)")!.getAttribute("alt")).toBe("p.png");
    expect(marks(pane)).toEqual(["[image not loaded: sub/gone.png]", "[image not loaded]"]);
  });

  it("the alt text has no markers, and a width in it is text", async () => {
    const { pane } = await draw("![**bold** `co` [sic] \\* &amp; a|300](p.png)", { "p.png": "p.png" });
    const img = pane.querySelector("img:not(.cm-widgetBuffer)")!;
    expect(img.getAttribute("alt")).toBe("bold co [sic] * & a|300");
    expect(img.getAttribute("width")).toBeNull();
  });

  it("a mark shows the alt text, or the address as written, cut after 120 characters and escaped", async () => {
    const long = `${"é".repeat(130)}.png`;
    const { pane } = await draw(`![](${long}) ![a\u202Eb](https://x.org/p.png) ![](HTTPS://x.org/é.png)`);
    expect(marks(pane)).toEqual([
      `[image not loaded: ${"é".repeat(120)}]`,
      "[web image, never downloaded: a\u27E8U+202E\u27E9b]",
      "[web image, never downloaded: HTTPS://x.org/é.png]",
    ]);
  });

  it("an address over 4,096 bytes names nothing and is not sent", async () => {
    const { pane } = await draw(`![a](${"é".repeat(2047)}.png) ![b](${"x".repeat(4093)}.png)`);
    expect(marks(pane)).toEqual(["[image not loaded: a]", "[image not loaded: b]"]);
    expect(asked()).toEqual([]);
  });

  it("an address outside the vault keeps its own mark whatever its length", async () => {
    const { pane } = await draw(`![a](data:image/png;base64,${"A".repeat(5000)}) ![b](https://x.org/${"p".repeat(5000)})`);
    expect(marks(pane)).toEqual(["[image not shown, not a file of this vault: a]", "[web image, never downloaded: b]"]);
    expect(asked()).toEqual([]);
  });

  it("past 1,000 targets and addresses together, every one is still answered", async () => {
    const targets = Array.from({ length: 700 }, (_, i) => `![[w${i}.png]]`);
    const addresses = Array.from({ length: 700 }, (_, i) => `![a](p${i}.png)`);
    const found = Object.fromEntries(Array.from({ length: 700 }, (_, i) => [`p${i}.png`, `p${i}.png`]));
    const { pane } = await draw([...targets, ...addresses].join(" "), found);
    expect(sources(pane)).toHaveLength(700);
    expect(marks(pane)).toHaveLength(700);
    expect(sent.every((call) => call.targets.length + (call.addresses?.length ?? 0) <= 1000)).toBe(true);
  }, 60_000);

  it("the pictures and the wikilinks of a note are asked for in one call, each picture once", async () => {
    const { pane } = await draw("![[w.png]] ![a](p.png) ![b](p.png) [![c](q.png)](https://x.org)", { "p.png": "p.png", "q.png": "q.png" });
    expect(sources(pane)).toEqual([url("p.png"), url("p.png"), url("q.png")]);
    const calls = sent.filter((call) => (call.addresses?.length ?? 0) > 0);
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({ targets: ["w.png"], addresses: ["p.png", "q.png"] });
  });

  it("`[[b.png]]` and `(b.png)` are answered apart", async () => {
    const { pane } = await draw("![[b.png]] ![a](b.png)", { "b.png": "near/b.png" });
    expect(sources(pane)).toEqual([url("near/b.png")]);
    expect(marks(pane)).toEqual(["[image not loaded: b.png]"]);
  });

  it("a picture added while the note is open is drawn with no key press", async () => {
    const found: Record<string, string | null> = {};
    const { pane, changed } = await draw("![a](late.png)", found);
    expect(marks(pane)).toEqual(["[image not loaded: a]"]);
    found["late.png"] = "late.png";
    changed();
    await settle();
    expect(sources(pane)).toEqual([url("late.png")]);
    expect(marks(pane)).toEqual([]);
  });

  it("what is no picture in CommonMark stays text", async () => {
    const { pane } = await draw("![a](my pic.png)", { "my pic.png": "my pic.png", my: "my.png" });
    expect(sources(pane)).toEqual([]);
    expect(marks(pane)).toEqual([]);
    expect(pane.textContent).toContain("![a](my pic.png)");
  });
});

describe("where the live preview differs", () => {
  it("the source shows while the caret is on its line, and the picture is drawn again when it leaves", async () => {
    const { pane } = await open("top\n\n![a](p.png)\n", "a.md", { "p.png": "p.png" }, true);
    const view = (await import("@codemirror/view")).EditorView.findFromDOM(pane)!;
    view.dispatch({ selection: { anchor: view.state.doc.line(3).from + 2 } });
    expect(sources(pane)).toEqual([]);
    expect(pane.textContent).toContain("![a](p.png)");
    view.dispatch({ selection: { anchor: 0 } });
    expect(sources(pane)).toEqual([url("p.png")]);
    expect(view.state.doc.toString()).toBe("top\n\n![a](p.png)\n");
  });

  it("in a table or callout both stay as written", async () => {
    const { pane } = await open("top\n\n| h |\n|---|\n| ![a](p.png) |\n\n> [!note] ![b](p.png)\n> ![c](p.png)\n", "a.md", { "p.png": "p.png" }, true);
    expect(sources(pane)).toEqual([]);
    expect(asked()).toEqual([]);
    expect(pane.textContent).toContain("![a](p.png)");
    expect(pane.textContent).toContain("![c](p.png)");
  });

  it("a reference stays as written; a quote that is no callout draws", async () => {
    const { pane } = await open("top\n\n![a][r]\n\n> ![b](p.png)\n\n[r]: p.png\n", "a.md", { "p.png": "p.png" }, true);
    expect(sources(pane)).toEqual([url("p.png")]);
    expect(asked()).toEqual(["p.png"]);
  });
});

describe("where the split preview differs", () => {
  it("draws a reference, and pictures in a table and a callout", async () => {
    const note = "![a][r]\n\n| h |\n|---|\n| ![b](é.png) |\n\n> [!note]\n> ![c](p.png)\n\n![d][w]\n\n[r]: é.png\n[w]: https://x.org/é.png\n";
    const { pane } = await open(note, "a.md", { "é.png": "é.png", "%C3%A9.png": "é.png", "p.png": "p.png" }, false);
    expect(sources(pane)).toEqual([url("é.png"), url("é.png"), url("p.png")]);
    expect(marks(pane)).toEqual(["[web image, never downloaded: d]"]);
  });
});

describe("a picture stored online only (ADR-0018)", () => {
  const atCaret = () => (wrapper!.vm as unknown as { onlineEmbedAtCaret(): string | null }).onlineEmbedAtCaret();

  it("has its placeholder in the split preview, no <img>, and nothing is downloaded", async () => {
    online.add("cloud.png");
    const { pane } = await open("![a](cloud.png)\n", "a.md", { "cloud.png": "cloud.png" }, false);
    expect(pane.querySelector('[data-testid="online-embed"]')).not.toBeNull();
    expect(sources(pane)).toEqual([]);
    expect(infos.every((args) => !args.hydrate)).toBe(true);
  });

  it.each(["![a](cloud.png)", "![[cloud.png]]"])("is found on the line of the caret, so that the command has it: %s", async (line) => {
    online.add("cloud.png");
    // The note opens with the caret on the picture's line: no `<img>` is ever drawn to fail.
    const { pane } = await open(`${line}\n`, "a.md", { "cloud.png": "cloud.png" }, true, { "cloud.png": "cloud.png" });
    const view = (await import("@codemirror/view")).EditorView.findFromDOM(pane)!;
    view.dispatch({ selection: { anchor: 3 } });
    await settle();
    expect(sources(pane)).toEqual([]);
    expect(atCaret()).toBe("cloud.png");
    expect(infos.filter((args) => args.path === "cloud.png")).toHaveLength(1);
    expect(infos.every((args) => !args.hydrate)).toBe(true);
  });
});
