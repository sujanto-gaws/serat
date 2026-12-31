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

  it("a focused result that gives way to the line leaves focus in the search field, where Esc closes", async () => {
    const item = { path: "A.md", title: "A", snippet: "x", kind: "note", location: null, sidecar_path: null };
    const search = vi.fn().mockResolvedValue({ kind: "ready", value: { kind: "hits", items: [item] } });
    const ipc = { search, onIndexChanged: () => Promise.resolve(() => undefined) } as unknown as PaneIpcAdapter;
    const wrapper = mount(SearchPanel, { props: { ipc, indexState: ready }, attachTo: document.body });
    const input = wrapper.get('[data-testid="search-input"]');
    await input.setValue("budget");
    await input.trigger("keydown", { key: "Enter" });
    await flushPromises();
    (wrapper.get(".serat-hit").element as HTMLElement).focus();
    await wrapper.setProps({ indexState: unavailable });
    await flushPromises();
    expect(document.activeElement).toBe(input.element);
    await input.trigger("keydown", { key: "Escape" });
    expect(wrapper.emitted("close")).toHaveLength(1);
    wrapper.unmount();
  });

  it("a focused backlink that gives way to the line leaves focus on the pane, and no key opens it", async () => {
    const link = { source_path: "B.md", source_title: "B", block: null, excerpt: "x", frontmatter_keys: [] };
    const backlinks = vi.fn().mockResolvedValue({ kind: "ready", value: [link] });
    const ipc = { backlinks, onIndexChanged: () => Promise.resolve(() => undefined) } as unknown as PaneIpcAdapter;
    const wrapper = mount(BacklinksPane, { props: { path: "a.md", ipc, minLoadingMs: 0, indexState: ready }, attachTo: document.body });
    await vi.waitFor(() => expect(wrapper.find(".serat-backlink").exists()).toBe(true));
    const pane = wrapper.get('[data-testid="backlinks"]');
    (pane.element as HTMLElement).focus();
    await flushPromises();
    expect(document.activeElement).toBe(wrapper.get(".serat-backlink").element);
    await wrapper.setProps({ indexState: unavailable });
    await flushPromises();
    expect(document.activeElement).toBe(pane.element);
    expect(pane.attributes("tabindex")).toBe("0");
    await pane.trigger("keydown", { key: "Enter" });
    expect(wrapper.emitted("open")).toBeUndefined();
    wrapper.unmount();
  });

  it("a query typed while the index was off runs once at Ready", async () => {
    // The run at Ready is still in flight when `index://changed` arrives.
    const search = vi.fn().mockResolvedValueOnce({ kind: "not_ready" }).mockReturnValue(new Promise(() => {}));
    let changed = (): void => undefined;
    const ipc = {
      search,
      onIndexChanged: (handler: () => void) => {
        changed = handler;
        return Promise.resolve(() => undefined);
      },
    } as unknown as PaneIpcAdapter;
    const wrapper = mount(SearchPanel, { props: { ipc, indexState: unavailable }, attachTo: document.body });
    await wrapper.get('[data-testid="search-input"]').setValue("budget");
    await wrapper.get('[data-testid="search-input"]').trigger("keydown", { key: "Enter" });
    await flushPromises();
    await wrapper.setProps({ indexState: ready });
    changed();
    await flushPromises();
    expect(search).toHaveBeenCalledTimes(2); // once while off, once at Ready
    wrapper.unmount();
  });

  it("a change that arrives while the query is being asked is not lost when the answer is not_ready", async () => {
    let answer = (_: unknown): void => undefined;
    const search = vi
      .fn()
      .mockReturnValueOnce(new Promise((resolve) => (answer = resolve)))
      .mockResolvedValue({ kind: "ready", value: { kind: "hits", items: [] } });
    let changed = (): void => undefined;
    const ipc = {
      search,
      onIndexChanged: (handler: () => void) => {
        changed = handler;
        return Promise.resolve(() => undefined);
      },
    } as unknown as PaneIpcAdapter;
    const wrapper = mount(SearchPanel, { props: { ipc, indexState: ready }, attachTo: document.body });
    await wrapper.get('[data-testid="search-input"]').setValue("budget");
    await wrapper.get('[data-testid="search-input"]').trigger("keydown", { key: "Enter" });
    changed();
    answer({ kind: "not_ready" });
    await flushPromises();
    expect(search).toHaveBeenCalledTimes(2);
    expect(wrapper.find('[data-testid="search-not-ready"]').exists()).toBe(false);
    wrapper.unmount();
  });

  it("one change during a query answered not_ready for good asks once more, not without end", async () => {
    let answer = (_: unknown): void => undefined;
    const search = vi
      .fn()
      .mockReturnValueOnce(new Promise((resolve) => (answer = resolve)))
      .mockResolvedValueOnce({ kind: "not_ready" })
      .mockResolvedValueOnce({ kind: "not_ready" })
      .mockReturnValue(new Promise(() => {})); // stops a runaway, which then shows as a third call
    let changed = (): void => undefined;
    const ipc = {
      search,
      onIndexChanged: (handler: () => void) => {
        changed = handler;
        return Promise.resolve(() => undefined);
      },
    } as unknown as PaneIpcAdapter;
    const wrapper = mount(SearchPanel, { props: { ipc, indexState: ready }, attachTo: document.body });
    await wrapper.get('[data-testid="search-input"]').setValue("budget");
    await wrapper.get('[data-testid="search-input"]').trigger("keydown", { key: "Enter" });
    changed();
    answer({ kind: "not_ready" });
    await flushPromises();
    expect(search).toHaveBeenCalledTimes(2);
    wrapper.unmount();
  });

  it("a focused recent search that gives way to the line leaves focus in the search field", async () => {
    const search = vi.fn().mockResolvedValue({ kind: "ready", value: { kind: "hits", items: [] } });
    const ipc = { search, onIndexChanged: () => Promise.resolve(() => undefined) } as unknown as PaneIpcAdapter;
    const wrapper = mount(SearchPanel, { props: { ipc, indexState: ready }, attachTo: document.body });
    const input = wrapper.get('[data-testid="search-input"]');
    await input.setValue("budget");
    await input.trigger("keydown", { key: "Enter" });
    await flushPromises();
    await input.setValue(""); // back to the recent searches
    await input.trigger("keydown", { key: "Enter" });
    await flushPromises();
    (wrapper.get('[data-testid="search-idle"] button').element as HTMLElement).focus();
    await wrapper.setProps({ indexState: unavailable });
    await flushPromises();
    expect(document.activeElement).toBe(input.element);
    wrapper.unmount();
  });

  it("focus outside the panel is not taken when the results give way", async () => {
    const item = { path: "A.md", title: "A", snippet: "x", kind: "note", location: null, sidecar_path: null };
    const search = vi.fn().mockResolvedValue({ kind: "ready", value: { kind: "hits", items: [item] } });
    const ipc = { search, onIndexChanged: () => Promise.resolve(() => undefined) } as unknown as PaneIpcAdapter;
    const wrapper = mount(SearchPanel, { props: { ipc, indexState: ready }, attachTo: document.body });
    const outside = document.body.appendChild(document.createElement("button"));
    await wrapper.get('[data-testid="search-input"]').setValue("budget");
    await wrapper.get('[data-testid="search-input"]').trigger("keydown", { key: "Enter" });
    await flushPromises();
    outside.focus();
    await wrapper.setProps({ indexState: unavailable });
    await flushPromises();
    expect(document.activeElement).toBe(outside);
    wrapper.unmount();
    outside.remove();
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
