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
    "Extraction off: documents cannot be read safely; cached documents stay searchable",
    "Serat reads a document only inside a sandbox, and it has none to use here, so it is not reading new documents. Your documents stay listed in Files and are not changed. You can keep editing and searching your notes.",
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

describe("what was reported (#386)", () => {
  const SERVICE =
    "The Windows Defender Firewall service (mpssvc) is not running. Serat needs it to keep a document's reader off the network. Start it and open the vault again.";
  const off = (detail?: string): ExtractionStatus => ({ state: "off", reason: "confinement_unavailable", ...(detail === undefined ? {} : { detail }) });
  const reported = '[data-testid="extraction-reported"]';
  const panel = '[data-testid="extraction-panel"]';

  it.each([off(SERVICE), { state: "off", reason: "added_later" as never, detail: SERVICE } as ExtractionStatus])(
    "%j: the panel shows it under its heading, between the description and Hide",
    async (status) => {
      const w = strip(status);
      const group = w.get(reported);
      expect(group.attributes("role")).toBe("group");
      expect(w.get(`#${group.attributes("aria-labelledby")}`).text()).toBe("What was reported");
      expect(group.findAll("p").map((p) => p.text())).toEqual([
        "What was reported",
        SERVICE,
        "Serat checks again when you open the vault.",
      ]);
      expect(group.findAll("bdi")).toHaveLength(1);
      const parts = [...w.get(panel).element.children];
      expect(parts.indexOf(group.element)).toBe(2);
      expect(parts.at(-1)!.textContent).toContain("Hide until Serat closes");
    },
  );

  it("is nowhere outside the panel: not the line, the tooltip, the description or the announcement", async () => {
    const w = strip();
    await w.setProps({ status: off(SERVICE) });
    const button = w.get(toggle);
    for (const text of [button.text(), button.attributes("title"), w.get(`#${button.attributes("aria-describedby")}`).text()]) {
      expect(text).not.toContain("mpssvc");
    }
    expect(w.get(live).text()).toBe("Extraction off: documents cannot be read safely; cached documents stay searchable");
  });

  it.each([off(), off(""), off("   "), off(" \n\t "), { state: "unavailable", reason: "start_failed", detail: SERVICE } as unknown as ExtractionStatus])(
    "%j adds nothing to the panel",
    (status) => {
      const w = strip(status);
      expect(w.find(reported).exists()).toBe(false);
      expect(w.get(panel).text()).not.toContain("checks again");
    },
  );

  it("shows markup and links as the letters they are, line breaks kept and overrides as codes", () => {
    const hostile = '<img src=x onerror=alert(1)> <a href="http://x.test">x</a>\nnext \u202Eline\u0007';
    const w = strip(off(hostile));
    const text = w.get(".extraction-reported-text");
    expect(text.element.textContent).toBe('<img src=x onerror=alert(1)> <a href="http://x.test">x</a>\nnext \u27E8U+202E\u27E9line\u27E8U+0007\u27E9');
    expect(w.get(panel).findAll("img, a")).toHaveLength(0);
  });

  it("changes in the panel without announcing, and a hidden fact stays hidden", async () => {
    const w = strip();
    await w.setProps({ status: off("first") });
    let changes = 0;
    const observer = new MutationObserver(() => (changes += 1));
    observer.observe(w.get(live).element, { childList: true, characterData: true, subtree: true });
    await w.setProps({ status: off("second") });
    await Promise.resolve();
    expect(changes).toBe(0);
    expect(w.get(reported).text()).toContain("second");
    observer.disconnect();
    await w.get('[data-testid="extraction-dismiss"]').trigger("click");
    await w.setProps({ status: off("third") });
    expect(w.find(toggle).exists()).toBe(false);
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
