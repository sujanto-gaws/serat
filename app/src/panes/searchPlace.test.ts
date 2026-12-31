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
    expect(row.get('[data-testid="hit-approximate"]').text()).toBe("approximate — this file has changed since it was indexed");
    expect(row.attributes("aria-label")).toBe(
      "vendor.xlsx, Slide 3 · Terms: an indemnity, approximate — this file has changed since it was indexed",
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
    expect(placeText({ locator: null, heading_path: null })).toBe("Place in the file not known");
  });

  it("renders hostile sheet names, ranges and headings as text, with control characters made visible", async () => {
    const hostile = '<img src=x onerror="alert(1)">\u202E';
    const w = await show([asset({ kind: "cells", sheet: hostile, range: "<b>A1</b>" }, "<script>x</script>")]);
    const row = w.get(".serat-hit");
    expect(row.find("img, script").exists()).toBe(false);
    expect(row.get('[data-testid="hit-place"]').element.children).toHaveLength(0);
    for (const text of [row.get('[data-testid="hit-place"]').text(), row.attributes("aria-label")!]) {
      expect(text).toContain('<img src=x onerror="alert(1)">⟨U+202E⟩');
      expect(text).toContain("<b>A1</b>");
      expect(text).toContain("<script>x</script>");
      expect(text).not.toContain("\u202E");
    }
  });

  it("cuts a very long untrusted string", () => {
    const text = placeText({ locator: { kind: "cells", sheet: "s".repeat(5000), range: "A1" }, heading_path: "h".repeat(5000) });
    expect(text.length).toBeLessThan(300);
  });
});
