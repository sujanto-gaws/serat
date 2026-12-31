// The back half of the search chain over extracted text (tasks #363 and #364; the front half is
// crates/serat-app/tests/search_chain.rs): the back end's real answers, from real files through the
// real workers and index, into the App's rows, status strip, viewer pane and editor.
// FR-NAV-08, FR-BIN-05, FR-BIN-06, NFR-SEC-03, US-06. Test cases TC-199 to TC-204.
//
// `searchChain.answers.json` is written by the Rust test only, which fails when it no longer says
// what the back end says. Nothing here edits an answer. The words expected are written out below,
// not derived from that file.

import { flushPromises, mount, type DOMWrapper, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import answersText from "./searchChain.answers.json?raw";

interface Answers {
  cases: Record<string, { query: string; answer: unknown }>;
  assets: Record<string, unknown>;
  notes: Record<string, { path: string; text: string }>;
}
const answers = JSON.parse(answersText) as Answers;

const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
let current = "";
const rendered: number[] = [];

vi.mock("@/viewers/pdfEngine", () => ({
  loadPdf: vi.fn(async () => ({
    numPages: 3,
    pageSize: async () => ({ width: 600, height: 800 }),
    render: async (n: number) => void rendered.push(n),
    destroy: () => undefined,
  })),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    calls.push({ cmd, args });
    const path = args.path as string;
    switch (cmd) {
      case "search": {
        const asked = answers.cases[current];
        if (args.query !== asked.query) return Promise.reject({ kind: "internal", message: "not the recorded query" });
        return Promise.resolve(structuredClone(asked.answer));
      }
      case "read_file":
        return path in answers.notes
          ? Promise.resolve(structuredClone(answers.notes[path]))
          : Promise.reject({ kind: "not_found", path });
      case "asset_info":
        return path in answers.assets
          ? Promise.resolve(structuredClone(answers.assets[path]))
          : Promise.reject({ kind: "not_found", path });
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

const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const rows = () => wrapper.findAll(".serat-hit");
const of = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const strip = () => wrapper.find("footer").text();
const settle = async () => {
  for (let i = 0; i < 4; i += 1) await flushPromises();
};

/** Runs the recorded query of `name` in the search panel. */
async function search(name: string): Promise<void> {
  current = name;
  const input = find("search-input");
  await input.setValue(answers.cases[name].query);
  await input.trigger("keydown", { key: "Enter" });
  await settle();
}
async function open(row: DOMWrapper<Element>): Promise<void> {
  await row.trigger("click");
  await settle();
}
const placeOf = (row: DOMWrapper<Element>) => row.find('[data-testid="hit-place"]').text();
const approximate = (row: DOMWrapper<Element>) => row.find('[data-testid="hit-approximate"]');
const matched = (row: DOMWrapper<Element>) => row.findAll(".serat-hit-snippet b").map((b) => b.text());
const snippetOf = (row: DOMWrapper<Element>) => row.find(".serat-hit-snippet").element.textContent ?? "";
/** The row whose snippet or place holds `text`. The order of rows is the ranking's, not ours. */
function rowWith(text: string): DOMWrapper<Element> {
  const found = rows().filter((row) => row.text().includes(text));
  expect(found, text).toHaveLength(1);
  return found[0];
}

beforeEach(async () => {
  calls.length = 0;
  rendered.length = 0;
  vi.stubGlobal("requestAnimationFrame", () => 0);
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open: null, exit_after_ready: false } as never;
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await flushPromises();
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "F", code: "KeyF", ctrlKey: true, shiftKey: true }));
  await flushPromises();
});
afterEach(() => {
  wrapper.unmount();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

/** Opens the only row and checks the row, its accessible name and the pane say `place`. */
async function opensAt(place: string): Promise<void> {
  const [row] = rows();
  expect(placeOf(row)).toBe(place);
  expect(row.attributes("aria-label")).toContain(place);
  expect(approximate(row).exists()).toBe(false);
  await open(row);
  expect(find("viewer-hit-place").text()).toBe(`Match in: ${place}`);
  expect(of("read_file")).toHaveLength(0);
  expect(strip()).not.toContain("approximate location");
}

const S = "S".repeat(120) + "\u2026";

describe("TC-199: hostile sizes", () => {
  it.each([
    ["xlsx_beside_huge_word", "indemnity", `Sheet \u201C${S}\u201D, cells A1:B1`],
    ["csv_beside_huge_word", "covenant", "Cells A1:B2"],
  ])("%s: cut text, the word highlighted, the pane at the place", async (name, word, place) => {
    await search(name);
    expect(rows()).toHaveLength(1);
    expect(matched(rows()[0])).toEqual([word]);
    expect(snippetOf(rows()[0]).startsWith("\u2026")).toBe(true);
    expect(snippetOf(rows()[0]).length).toBeLessThanOrEqual(1024);
    await opensAt(place);
  });

  it.each([
    ["xlsx_huge_word", "z", `Sheet \u201C${S}\u201D, cells A1:B1`],
    ["csv_huge_word", "q", "Cells A1:B2"],
  ])("%s: a match longer than the snippet stays highlighted to the cut", async (name, letter, place) => {
    await search(name);
    const [run, ...more] = matched(rows()[0]);
    expect(more).toEqual([]);
    expect(run).toMatch(new RegExp(`^${letter}{500,1024}$`));
    expect(snippetOf(rows()[0]).endsWith("\u2026")).toBe(true);
    expect(snippetOf(rows()[0]).length).toBeLessThanOrEqual(1024);
    await opensAt(place);
  });

  it("a heading path: cut to 120 characters, then the override made visible", async () => {
    await search("docx_huge_headings");
    expect(matched(rows()[0])).toEqual(["warranty"]);
    await opensAt(`Section 3 \u00B7 ${"h".repeat(118)}\u27E8U+202E\u27E9\u200B\u2026`);
  });
});

describe("TC-200: two sheets with one cut name", () => {
  it("are two rows, and each opens at its own range", async () => {
    await search("twin_sheets");
    expect(rows()).toHaveLength(2);
    const first = rowWith("saffron first");
    const second = rowWith("saffron second");
    expect(placeOf(first)).toBe(`Sheet \u201C${S}\u201D, cells A1:B1`);
    expect(placeOf(second)).toBe(`Sheet \u201C${S}\u201D, cells A10:B10`);
    for (const [row, range] of [
      [second, "A10:B10"],
      [first, "A1:B1"],
      [second, "A10:B10"],
    ] as const) {
      await open(row);
      expect(find("viewer-hit-place").text()).toBe(`Match in: Sheet \u201C${S}\u201D, cells ${range}`);
    }
  });
});

describe("TC-201: the stat time ran out", () => {
  const words = "approximate \u2014 this file may have changed since it was indexed";
  const onStrip = "approximate location \u2014 this file may have changed since it was indexed";

  it("marks the binary on its row and the status strip, and not the note", async () => {
    await search("out_of_time");
    const binary = rowWith("item");
    const note = rowWith("in a note");
    expect(approximate(binary).text()).toBe(words);
    expect(binary.attributes("aria-label")).toContain(words);
    expect(approximate(note).exists()).toBe(false);
    expect(note.attributes("aria-label")).not.toContain("approximate");
    await open(binary);
    expect(strip()).toContain(onStrip);
    await open(note);
    expect(of("read_file").map((c) => c.args.path)).toEqual(["pantry.md"]);
    expect(strip()).not.toContain("approximate location");
  });

  it("marks neither when both were checked", async () => {
    await search("note_and_binary");
    expect(rows()).toHaveLength(2);
    expect(wrapper.find('[data-testid="hit-approximate"]').exists()).toBe(false);
    await open(rowWith("item"));
    expect(strip()).not.toContain("approximate location");
  });
});

describe("TC-202: a sidecar note and its asset both match", () => {
  it("are two rows: the sidecar opens at its block, the asset at its page", async () => {
    await search("sidecar_and_asset");
    expect(rows()).toHaveLength(2);
    const sidecar = rowWith("signed by Ayu");
    const asset = rowWith("inside a");
    expect(placeOf(sidecar)).toBe("Metadata note");
    expect(placeOf(asset)).toBe("Page 3");
    await open(sidecar);
    expect(of("read_file").map((c) => c.args.path)).toEqual(["report.pdf.md"]);
    const editor = wrapper.findComponent(CodeMirrorEditor).vm as unknown as {
      getText(): string;
      getView(): { state: { selection: { main: { head: number } } } };
    };
    const text = answers.notes["report.pdf.md"].text;
    expect(editor.getText()).toBe(text);
    expect(editor.getView().state.selection.main.head).toBe(text.indexOf("The form is signed"));
    expect(find("viewer-host").exists()).toBe(false);
    expect(strip()).not.toContain("approximate location");
    await open(asset);
    expect((find("pdf-page").element as HTMLInputElement).value).toBe("3");
    expect(rendered.at(-1)).toBe(3);
    expect(of("read_file")).toHaveLength(1);
  });
});

describe("TC-203: hidden and direction characters in a sheet name", () => {
  // What search-panel.md says of codes in prose: overrides and isolates are shown; the zero-width
  // space, tag characters and the soft hyphen are not among them and pass as they are.
  it.each([
    ["hidden_at_cut", `${"a".repeat(118)}\u27E8U+202E\u27E9\u200B\u2026`],
    ["override_at_worker_cut", `${"b".repeat(120)}\u2026`],
    ["hidden_short", "Q3\u27E8U+202E\u27E9xslx\u200B\u{E0041}\u00AD\u27E8U+2066\u27E9end"],
  ])("%s", async (name, sheet) => {
    await search(name);
    const [row] = rows();
    expect(row.findAll('[data-testid="hit-place"] bdi')[0].element.textContent).toBe(sheet);
    await opensAt(`Sheet \u201C${sheet}\u201D, cells A1:B1`);
    expect(wrapper.text()).not.toMatch(/[\u202A-\u202E\u2066-\u2069\uFFFD]/);
    expect(row.attributes("aria-label")).not.toMatch(/[\u202A-\u202E\u2066-\u2069\uFFFD]/);
  });
});

describe("TC-204: one hit of each format", () => {
  it("PDF opens at its page", async () => {
    await search("pdf");
    expect(placeOf(rows()[0])).toBe("Page 3");
    expect(matched(rows()[0])).toEqual(["Third"]);
    await open(rows()[0]);
    expect((find("pdf-page").element as HTMLInputElement).value).toBe("3");
    expect(rendered.at(-1)).toBe(3);
    expect(of("read_file")).toHaveLength(0);
  });

  it.each([
    ["pptx", "galangal", "Slide 2"],
    ["xlsx", "nutmeg", "Sheet \u201CStock\u201D, cells A51:B60"],
    ["csv", "turmeric", "Cells A51:B60"],
    ["docx", "lemongrass", "Section 2 \u00B7 Kitchen"],
    ["epub", "tamarind", "Part 2 \u00B7 Two"],
    ["eml_part", "candlenut", "Part 3 \u00B7 Rapat pagi"],
    ["eml_message", "Rapat", "Message"],
  ])("%s names its place on the row and in the pane", async (name, word, place) => {
    await search(name);
    expect(rows()).toHaveLength(1);
    expect(matched(rows()[0])).toEqual([word]);
    await opensAt(place);
  });
});
