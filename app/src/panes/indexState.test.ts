// The panes follow the index state (#394; FR-NAV-02, FR-NAV-04; index-state-copy.md, "Panes and query blocks").

import { flushPromises, mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

import type { IndexState } from "@/ipc/generated/IndexState";
import type { PaneIpcAdapter } from "@/ipc/paneAdapter";
import BacklinksPane from "@/panes/BacklinksPane.vue";
import SearchPanel from "@/panes/SearchPanel.vue";

const unavailable: IndexState = { kind: "unavailable", message: "x", path: "/p" };
const ready: IndexState = { kind: "ready", note_count: 1 };

describe("the panes and the index state", () => {
  it.each([
    [unavailable, "Backlinks are off. See the status bar."],
    [{ kind: "opening", reason: "index_held_by_another_process" }, "Waiting for another Serat session. See the status bar."],
    [{ kind: "rebuilding", reason: "no_index", done: 0, total: 1, walk_complete: false }, "Building the index \u2014 backlinks available shortly."],
  ] as const)("backlinks say %o in place of the list, and read it again at Ready", async (state, line) => {
    const backlinks = vi.fn().mockResolvedValue({ kind: "ready", value: [] });
    const ipc = { backlinks, onIndexChanged: () => Promise.resolve(() => undefined) } as unknown as PaneIpcAdapter;
    const wrapper = mount(BacklinksPane, { props: { path: "a.md", ipc, minLoadingMs: 0, indexState: ready } });
    await vi.waitFor(() => expect(wrapper.text()).toContain("Nothing links here yet."));
    await wrapper.setProps({ indexState: state });
    expect(wrapper.get('[data-testid="backlinks-off"]').text()).toBe(line);
    expect(wrapper.text()).not.toContain("Nothing links here yet.");
    expect(backlinks).toHaveBeenCalledTimes(1);
    await wrapper.setProps({ indexState: ready });
    await flushPromises();
    expect(wrapper.find('[data-testid="backlinks-off"]').exists()).toBe(false);
    expect(backlinks).toHaveBeenCalledTimes(2);
  });

  it("search runs the query again at Ready, with no key or press", async () => {
    const search = vi.fn().mockResolvedValue({ kind: "ready", value: { kind: "hits", items: [] } });
    const ipc = { search, onIndexChanged: () => Promise.resolve(() => undefined) } as unknown as PaneIpcAdapter;
    const wrapper = mount(SearchPanel, { props: { ipc, indexState: ready } });
    await wrapper.get('[data-testid="search-input"]').setValue("budget");
    await wrapper.get('[data-testid="search-input"]').trigger("keydown", { key: "Enter" });
    await flushPromises();
    expect(search).toHaveBeenCalledTimes(1);
    await wrapper.setProps({ indexState: unavailable });
    expect(wrapper.get('[data-testid="search-off"]').text()).toBe("Search is off. See the status bar.");
    expect(wrapper.find('[data-testid="search-none"]').exists()).toBe(false);
    await wrapper.setProps({ indexState: ready });
    await flushPromises();
    expect(search).toHaveBeenCalledTimes(2);
    expect(wrapper.find('[data-testid="search-off"]').exists()).toBe(false);
  });
});
