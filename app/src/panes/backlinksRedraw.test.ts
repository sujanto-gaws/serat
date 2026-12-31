// Task #374 (FR-NAV-04, NFR-PRF-02, C-06): a save brings `index://changed`, so the backlinks pane counts its
// reads and what it draws again. `splitSnippet` runs once for each row drawn.

import { mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Backlink } from "@/ipc/generated/Backlink";
import type { PaneIpcAdapter } from "@/ipc/paneAdapter";
import BacklinksPane from "@/panes/BacklinksPane.vue";
import { splitSnippet } from "@/panes/text";

vi.mock("@/panes/text", async (original) => {
  const actual = await original<typeof import("@/panes/text")>();
  return { ...actual, splitSnippet: vi.fn(actual.splitSnippet) };
});

function ipcWith(overrides: Partial<PaneIpcAdapter>) {
  let changed: () => void = () => undefined;
  const ipc: PaneIpcAdapter = {
    openTree: vi.fn(),
    markTree: vi.fn(),
    search: vi.fn(),
    backlinks: vi.fn(),
    onIndexChanged: vi.fn(async (handler: () => void) => {
      changed = handler;
      return () => undefined;
    }),
    ...overrides,
  };
  return { ipc, fireChanged: () => changed() };
}

const link = (source: string, id: number, excerpt: string): Backlink => ({
  source_path: source,
  source_title: null,
  block: { block_id: id, ord: 0, heading_path: null, byte_start: 0, byte_end: 1, note_hash: "h" },
  excerpt,
});

/** The pane's state object: a new one is a change, whether or not anything on screen differs. */
const stateOf = (wrapper: { vm: unknown }) => (wrapper.vm as { $: { setupState: { state: unknown } } }).$.setupState.state;
const drawn = () => vi.mocked(splitSnippet).mock.calls.length;

describe("BacklinksPane while saves happen (#374, NFR-PRF-02)", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const many = () => [link("A.md", 1, "a one"), link("A.md", 2, "a two"), link("B.md", 3, "b"), link("C.md", 4, "c")];
  const ready = (value: Backlink[]) => ({ kind: "ready", value: structuredClone(value) });
  const watched = (element: Element) => {
    const mutations: MutationRecord[] = [];
    const observer = new MutationObserver((records) => mutations.push(...records));
    observer.observe(element, { subtree: true, childList: true, attributes: true, characterData: true });
    return mutations;
  };

  async function shown() {
    const backlinks = vi.fn().mockResolvedValue(ready(many()));
    const { ipc, fireChanged } = ipcWith({ backlinks });
    const wrapper = mount(BacklinksPane, { props: { path: "T.md", ipc }, attachTo: document.body });
    await vi.advanceTimersByTimeAsync(150);
    const mutations = watched(wrapper.element);
    vi.mocked(splitSnippet).mockClear();
    const changed = async (value: Backlink[]) => {
      backlinks.mockResolvedValueOnce(ready(value));
      fireChanged();
      await vi.advanceTimersByTimeAsync(10);
    };
    const rows = () => wrapper.findAll(".serat-backlink").map((r) => r.element as HTMLElement);
    /** Tabs in and moves down to the entry at `index`. */
    const focusRow = async (index: number) => {
      (wrapper.element as HTMLElement).focus();
      await vi.advanceTimersByTimeAsync(0);
      for (let i = 0; i < index; i += 1) await wrapper.get("section").trigger("keydown", { key: "ArrowDown" });
      await vi.advanceTimersByTimeAsync(0);
    };
    return { wrapper, backlinks, fireChanged, mutations, changed, rows, focusRow };
  }

  it("joins the events that arrive during a read into one more read", async () => {
    const { wrapper, backlinks, fireChanged } = await shown();
    let release!: (v: unknown) => void;
    backlinks.mockReturnValueOnce(new Promise((r) => (release = r)));
    for (let i = 0; i < 10; i += 1) fireChanged();
    expect(backlinks).toHaveBeenCalledTimes(2);
    release(ready(many()));
    await vi.advanceTimersByTimeAsync(10);
    expect(backlinks).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(1000);
    expect(backlinks).toHaveBeenCalledTimes(3);
    wrapper.unmount();
  });

  it("draws nothing for an equal answer and leaves focus where it is", async () => {
    const { wrapper, backlinks, changed, mutations, rows, focusRow } = await shown();
    await focusRow(1);
    mutations.length = 0;
    vi.mocked(splitSnippet).mockClear();
    const before = stateOf(wrapper);
    await changed(many());
    expect(stateOf(wrapper)).toBe(before);
    expect(drawn()).toBe(0);
    expect(backlinks).toHaveBeenCalledTimes(2);
    expect(mutations).toHaveLength(0);
    expect(document.activeElement).toBe(rows()[1]);
    wrapper.unmount();
  });

  it.each([
    ["an empty answer", { kind: "ready", value: [] }],
    ["a not-ready index", { kind: "not_ready", state: { kind: "opening" } }],
  ])("draws nothing for %s repeated", async (_name, answer) => {
    const backlinks = vi.fn().mockResolvedValue(answer);
    const { ipc, fireChanged } = ipcWith({ backlinks });
    const wrapper = mount(BacklinksPane, { props: { path: "T.md", ipc } });
    await vi.advanceTimersByTimeAsync(150);
    const mutations = watched(wrapper.element);
    const before = stateOf(wrapper);
    fireChanged();
    await vi.advanceTimersByTimeAsync(10);
    expect(stateOf(wrapper)).toBe(before);
    expect(backlinks).toHaveBeenCalledTimes(2);
    expect(mutations).toHaveLength(0);
    wrapper.unmount();
  });

  it("draws again only the group that differs, and keeps the current entry and its focus", async () => {
    const { wrapper, changed, mutations, rows, focusRow } = await shown();
    await focusRow(3);
    const before = rows();
    mutations.length = 0;
    vi.mocked(splitSnippet).mockClear();
    await changed([...many().slice(0, 2), link("A.md", 9, "a new"), ...many().slice(2)]);
    const after = rows();
    expect(drawn()).toBe(3); // A.md's rows and no other group's
    expect(after).toHaveLength(5);
    expect(after[3]).toBe(before[2]);
    expect(after[4]).toBe(before[3]);
    expect(document.activeElement).toBe(after[4]);
    expect(after[4].classList.contains("serat-backlink-focused")).toBe(true);
    const untouched = [before[2], before[3]].map((row) => row.closest(".serat-backlinks-group")!);
    expect(mutations.filter((m) => untouched.some((g) => g.contains(m.target)))).toEqual([]);
    await wrapper.findAll(".serat-backlink")[3].trigger("click");
    expect(wrapper.emitted("open")?.[0][0]).toMatchObject({ path: "B.md", block: { block_id: 3 } });
    wrapper.unmount();
  });

  it("puts focus on an entry that is left when the current one is gone", async () => {
    const { wrapper, changed, rows, focusRow } = await shown();
    await focusRow(0);
    await changed(many().slice(2));
    await vi.advanceTimersByTimeAsync(0);
    expect(document.activeElement).toBe(rows()[0]);
    wrapper.unmount();
  });
});
