// The status strip's extraction fact (#261; index-state-copy.md "Extraction off or unavailable";
// FR-BIN-07..10, NFR-USE-03, ADR-0024 Amendment 3).

import { mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, describe, expect, it } from "vitest";

import ExtractionNotice from "@/extraction/ExtractionNotice.vue";
import { describeExtraction } from "@/extraction/extractionText";
import type { ExtractionStatus } from "@/ipc/generated/ExtractionStatus";
import { useVaultStore } from "@/stores/vault";

const CASES: Array<[ExtractionStatus, string, string]> = [
  [
    { state: "off", reason: "confinement_unavailable" },
    "Extraction off: documents cannot be read safely on this system; cached documents stay searchable",
    "Serat reads a document only inside a sandbox",
  ],
  [
    { state: "unavailable", reason: "workers_missing" },
    "Extraction off: the document readers are not installed; cached documents stay searchable",
    "Reinstalling Serat restores them.",
  ],
  [
    { state: "unavailable", reason: "start_failed" },
    "Extraction off: it could not start; cached documents stay searchable",
    "Opening the vault again tries again.",
  ],
  [
    { state: "unavailable", reason: "added_later" as never },
    "Extraction off; cached documents stay searchable",
    "Serat is not reading new documents.",
  ],
];

let mounted: Array<{ unmount(): void }> = [];
afterEach(() => {
  for (const w of mounted.splice(0)) w.unmount();
});

function strip(status: ExtractionStatus | null = null) {
  const wrapper = mount(ExtractionNotice, { props: { status }, attachTo: document.body });
  mounted.push(wrapper);
  return wrapper;
}
const toggle = '[data-testid="extraction-toggle"]';
const live = '[data-testid="extraction-live"]';

describe("extraction strip fact", () => {
  it.each(CASES)("%j: line, description, disclosure and one announcement", async (status, text, detail) => {
    const w = strip();
    await w.setProps({ status });
    const button = w.get(toggle);
    expect(button.text()).toBe(text);
    expect(button.attributes("title")).toContain(detail);
    expect(w.get(`#${button.attributes("aria-describedby")}`).text()).toContain(detail);
    expect(w.get(live).text()).toBe(text);
    expect(button.attributes("aria-expanded")).toBe("false");
    const panel = w.get(`#${button.attributes("aria-controls")}`);
    expect(panel.isVisible()).toBe(false);
    await button.trigger("click");
    expect(button.attributes("aria-expanded")).toBe("true");
    expect(panel.isVisible()).toBe(true);
    expect(panel.text()).toContain("cached documents stay searchable");
    expect(panel.text()).toContain(detail);
  });

  it.each([null, { state: "on" } as const])("%j shows and says nothing", async (status) => {
    const w = strip({ state: "unavailable", reason: "start_failed" });
    await w.setProps({ status });
    expect(w.find(toggle).exists()).toBe(false);
    expect(w.get(live).text()).toBe("");
  });

  it("announces a change of reason, not a repeat of the same fact", async () => {
    const w = strip();
    await w.setProps({ status: { state: "unavailable", reason: "start_failed" } });
    const region = w.get(live).element;
    let changes = 0;
    const observer = new MutationObserver(() => (changes += 1));
    observer.observe(region, { childList: true, characterData: true, subtree: true });
    await w.setProps({ status: { state: "unavailable", reason: "start_failed" } });
    await Promise.resolve();
    expect(changes).toBe(0);
    await w.setProps({ status: { state: "unavailable", reason: "workers_missing" } });
    expect(region.textContent).toContain("not installed");
    observer.disconnect();
  });

  it("Escape closes the panel and returns focus to the line", async () => {
    const w = strip({ state: "unavailable", reason: "start_failed" });
    await w.get(toggle).trigger("click");
    (w.get('[data-testid="extraction-dismiss"]').element as HTMLElement).focus();
    await w.get('[data-testid="extraction-dismiss"]').trigger("keydown", { key: "Escape" });
    expect(w.get(toggle).attributes("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(w.get(toggle).element);
  });

  it("closes on a press outside", async () => {
    const w = strip({ state: "unavailable", reason: "start_failed" });
    await w.get(toggle).trigger("click");
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    await w.vm.$nextTick();
    expect(w.get(toggle).attributes("aria-expanded")).toBe("false");
  });

  it("dismissal holds for that reason until Serat closes, hands focus on, and a new reason shows", async () => {
    const status: ExtractionStatus = { state: "unavailable", reason: "start_failed" };
    const w = strip(status);
    await w.get(toggle).trigger("click");
    const dismiss = w.get('[data-testid="extraction-dismiss"]');
    (dismiss.element as HTMLElement).focus();
    await dismiss.trigger("click");
    await w.vm.$nextTick();
    expect(w.find(toggle).exists()).toBe(false);
    expect(w.emitted("focus-fallback")).toHaveLength(1);
    // Another vault open: the field goes absent, then the same fact comes back.
    await w.setProps({ status: null });
    await w.setProps({ status });
    expect(w.find(toggle).exists()).toBe(false);
    expect(w.get(live).text()).toBe("");
    await w.setProps({ status: { state: "unavailable", reason: "workers_missing" } });
    expect(w.get(toggle).text()).toContain("not installed");
  });

  it("has no line for a state the strip does not show", () => {
    expect(describeExtraction(null)).toBeNull();
    expect(describeExtraction({ state: "on" })).toBeNull();
  });
});

describe("vault store: IndexStatus.extraction", () => {
  const ready = { kind: "ready", note_count: 1 } as never;
  const off: ExtractionStatus = { state: "off", reason: "confinement_unavailable" };

  it("follows the status and clears when absent", () => {
    setActivePinia(createPinia());
    const store = useVaultStore();
    store.applyIndexStatus({ state: ready, extraction: off }, "event");
    expect(store.extraction).toEqual(off);
    store.applyIndexStatus({ state: ready }, "event");
    expect(store.extraction).toBeNull();
  });

  it("is dropped with the vault it belongs to", () => {
    setActivePinia(createPinia());
    const store = useVaultStore();
    store.applyIndexStatus({ state: ready, extraction: off }, "event");
    store.openFailed();
    expect(store.extraction).toBeNull();
  });
});
