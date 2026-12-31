// The search panel's rows for hits with a place (FR-NAV-08, FR-BIN-06): words, accessible name, untrusted text.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

import type { Locator } from "@/ipc/generated/Locator";
import type { SearchHit } from "@/ipc/generated/SearchHit";
import type { PaneIpcAdapter } from "@/ipc/paneAdapter";
import { placeText } from "./hitPlace";
import SearchPanel from "./SearchPanel.vue";

const asset = (locator: Locator | null, heading_path: string | null = null, extra: Partial<SearchHit> = {}): SearchHit => ({
  path: "d/vendor.xlsx",
  title: null,
  kind: "asset",
  mime: "application/vnd.ms-excel",
  sidecar_path: null,
  location: { kind: "asset", block_id: 1, heading_path, locator },
  changed_since_indexed: false,
  snippet: "an \u0002indemnity\u0003",
  ...extra,
});

async function show(items: SearchHit[]): Promise<VueWrapper> {
  const ipc = {
    search: vi.fn().mockResolvedValue({ kind: "ready", value: { kind: "hits", items } }),
    onIndexChanged: () => Promise.resolve(() => undefined),
  } as unknown as PaneIpcAdapter;
  const wrapper = mount(SearchPanel, { props: { ipc } });
  const input = wrapper.get('[data-testid="search-input"]');
  await input.setValue("indemnity");
  await input.trigger("keydown", { key: "Enter" });
  await flushPromises();
  return wrapper;
}

describe("SearchPanel: where a hit is", () => {
  it("names the place in the row and in the row's accessible name, with the approximate marker", async () => {
    const w = await show([asset({ kind: "slide", slide: 3 }, "Terms", { changed_since_indexed: true })]);
    const row = w.get(".serat-hit");
    expect(row.get('[data-testid="hit-place"]').text()).toBe("Slide 3 · Terms");
    expect(row.get('[data-testid="hit-approximate"]').text()).toBe("approximate — this file may have changed since it was indexed");
    expect(row.attributes("aria-label")).toBe(
      "vendor.xlsx, Slide 3 · Terms: an indemnity, approximate — this file may have changed since it was indexed",
    );
  });

  it("shows a sidecar and its asset's text as two rows that say which is which", async () => {
    const sidecar = asset(null, null, {
      sidecar_path: "d/vendor.xlsx.md",
      location: {
        kind: "note", block_id: 2, ord: 0, byte_start: 0, byte_end: 1, heading_path: null, note_hash: "h",
      },
    });
    const w = await show([sidecar, asset({ kind: "page", page: 2 })]);
    expect(w.findAll('[data-testid="hit-place"]').map((p) => p.text())).toEqual(["Metadata note", "Page 2"]);
  });

  it("says nothing about a place for a property-only hit, and says so when the locator is unreadable", async () => {
    const w = await show([asset(null, null, { location: null, snippet: null })]);
    expect(w.find('[data-testid="hit-place"]').exists()).toBe(false);
    expect(placeText({ locator: null, heading_path: null, mime: null })).toBe("Place in the file not known");
  });

  it("renders hostile sheet names, ranges and headings as text, with control characters made visible", async () => {
    const hostile = '<img src=x onerror="alert(1)">\u202E';
    const w = await show([asset({ kind: "cells", sheet: hostile, range: "<b>A1</b>" }, "<script>x</script>")]);
    const row = w.get(".serat-hit");
    expect(row.find("img, script").exists()).toBe(false);
    // Only the isolates around the file's own text: nothing in it became markup.
    expect([...row.get('[data-testid="hit-place"]').element.querySelectorAll("*")].map((e) => e.tagName)).toEqual(["BDI", "BDI", "BDI"]);
    for (const text of [row.get('[data-testid="hit-place"]').text(), row.attributes("aria-label")!]) {
      expect(text).toContain('<img src=x onerror="alert(1)">⟨U+202E⟩');
      expect(text).toContain("<b>A1</b>");
      expect(text).toContain("<script>x</script>");
      expect(text).not.toContain("\u202E");
    }
  });

  it("leaves right-to-left and Persian prose as written, each piece isolated", async () => {
    const hebrew = "\u05E9\u05DC\u05D5\u05DD\u200F (\u05E2\u05D5\u05DC\u05DD)\u061C\u200E";
    const persian = "\u0645\u06CC\u200C\u062E\u0648\u0627\u0647\u0645\u200D";
    const w = await show([
      asset({ kind: "cells", sheet: hebrew, range: "A1" }, persian, { title: persian, snippet: `${hebrew} \u0002${persian}\u0003` }),
    ]);
    const row = w.get(".serat-hit");
    expect(row.get(".serat-hit-title bdi").element.textContent).toBe(persian);
    expect(row.get(".serat-hit-snippet > bdi").element.textContent).toBe(`${hebrew} ${persian}`);
    expect(row.findAll('[data-testid="hit-place"] bdi').map((b) => b.element.textContent)).toEqual([hebrew, "A1", persian]);
    expect(row.attributes("aria-label")).toContain(persian);
    expect(row.element.textContent).not.toContain("⟨U+");
  });

  it("shows overrides, isolates and controls in prose as codes; a name without a title loses the marks too", async () => {
    const w = await show([
      asset({ kind: "section", section: 1 }, "h\u202Eh", { title: "t\u2067t", snippet: "s\u202As\u0007", path: "d\u200F/n\u200Fn.xlsx" }),
      asset(null, null, { path: "d/n\u200Fn.xlsx", location: null }),
    ]);
    const [titled, untitled] = w.findAll(".serat-hit");
    expect(titled.get(".serat-hit-title").text()).toBe("t⟨U+2067⟩t");
    expect(titled.get(".serat-hit-snippet").text()).toBe("s⟨U+202A⟩s⟨U+0007⟩");
    expect(titled.get('[data-testid="hit-place"]').text()).toBe("Part 1 · h⟨U+202E⟩h");
    expect(titled.get(".serat-hit-folder").text()).toBe("d⟨U+200F⟩");
    expect(untitled.get(".serat-hit-title").text()).toBe("n⟨U+200F⟩n.xlsx");
  });

  it("shows a zero-width space or soft hyphen hidden in a file or folder name", async () => {
    const w = await show([asset(null, null, { path: "a\u200Bb/in\u00ADvoice.p\u200Bdf", location: null })]);
    const row = w.get(".serat-hit");
    expect(row.get(".serat-hit-title").text()).toBe("in⟨U+00AD⟩voice.p⟨U+200B⟩df");
    expect(row.get(".serat-hit-folder").text()).toBe("a⟨U+200B⟩b");
    expect(row.get(".serat-hit-kind").text()).toBe("P⟨U+200B⟩DF");
  });

  it.each([
    ["null", null],
    ["absent", undefined],
  ])("marks a binary's place approximate when the check was not made (%s), and leaves a note hit as it is", async (_name, value) => {
    const unchecked = { changed_since_indexed: value as unknown as boolean | undefined };
    const note: SearchHit["location"] = {
      kind: "note", block_id: 2, ord: 0, byte_start: 0, byte_end: 1, heading_path: null, note_hash: "h",
    };
    const w = await show([
      asset({ kind: "page", page: 2 }, null, unchecked),
      asset(null, null, { ...unchecked, path: "d/n.md", kind: "note", location: note }),
      asset(null, null, { ...unchecked, location: null, snippet: null }),
    ]);
    const [binary, ...others] = w.findAll(".serat-hit");
    expect(binary.get('[data-testid="hit-approximate"]').text()).toBe("approximate — this file may have changed since it was indexed");
    expect(binary.attributes("aria-label")).toContain("approximate");
    for (const row of others) expect(row.find('[data-testid="hit-approximate"]').exists()).toBe(false);
  });

  it("draws a snippet, heading and sheet name that arrive cut off", async () => {
    const w = await show([
      asset({ kind: "cells", sheet: "Budg", range: "A1" }, "Terms of pay", { snippet: "ring the \u0002indemn" }),
      asset({ kind: "page", page: 1 }, null, { snippet: "nity\u0003 clause" }),
    ]);
    const snippets = w.findAll(".serat-hit-snippet");
    expect(snippets.map((s) => s.text())).toEqual(["ring the indemn", "nity clause"]);
    expect(snippets[0].get("b").text()).toBe("indemn");
  });

  it("cuts a very long untrusted string", () => {
    const text = placeText({ locator: { kind: "cells", sheet: "s".repeat(5000), range: "A1" }, heading_path: "h".repeat(5000), mime: null });
    expect(text.length).toBeLessThan(300);
  });

  const DOCX = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
  it.each([
    [DOCX, 0, "Before the first heading"],
    [DOCX, 2, "Section 2"],
    ["message/rfc822", 1, "Message"],
    ["message/rfc822", 3, "Part 3"],
    ["application/epub+zip", 1, "Part 1"],
    [null, 2, "Part 2"],
  ])("names a section by the format: %s %i", async (mime, section, words) => {
    const w = await show([asset({ kind: "section", section }, null, { mime })]);
    expect(w.get('[data-testid="hit-place"]').text()).toBe(words);
  });

  it("labels the kind with the extension, never the MIME type", async () => {
    const w = await show([asset(null), asset(null, null, { path: "d/README", location: null })]);
    expect(w.findAll(".serat-hit-kind").map((k) => k.text())).toEqual(["XLSX", "file"]);
  });

  it("makes bidi controls visible in the title, folder, snippet and accessible name, and keeps line breaks", async () => {
    const w = await show([
      asset(null, null, { path: "a\u202Eb/inv\u202Excod.csv", snippet: "one\ntwo \u0002x\u2066y\u0003", location: null }),
    ]);
    const row = w.get(".serat-hit");
    for (const text of [row.element.textContent!, row.attributes("aria-label")!]) {
      expect(text).not.toMatch(/[\u202E\u2066]/);
      expect(text).toContain("inv⟨U+202E⟩xcod.csv");
      expect(text).toContain("one\ntwo x⟨U+2066⟩y");
    }
    expect(row.get(".serat-hit-folder").text()).toBe("a⟨U+202E⟩b");
  });
});
