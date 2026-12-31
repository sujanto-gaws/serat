// The online-only line under the search results (unread-notes.md, *Search and online-only files*; #403; US-05,
// FR-NAV-01, FR-VLT-12, NFR-USE-01): when it shows, what it says, and where focus goes when its list closes.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Handler = (event: { payload: unknown }) => void;
const handlers = new Map<string, Handler[]>();
const calls: string[] = [];
let answer: () => Promise<unknown>;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) => {
    calls.push(cmd);
    switch (cmd) {
      case "search":
        return answer();
      case "not_local_list":
        return Promise.resolve({
          kind: "ready",
          value: {
            total: 2,
            entries: [
              { path: "holiday.jpg", size: 4096, kind: "asset" },
              { path: "clip.mp4", size: 4096, kind: "asset" },
            ],
          },
        });
      case "open_tree":
        return Promise.resolve();
      default:
        return new Promise(() => {});
    }
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: Handler) => {
    handlers.set(name, [...(handlers.get(name) ?? []), handler]);
    return Promise.resolve(() => undefined);
  }),
}));

const { default: App } = await import("./App.vue");

const hit = { path: "a.md", title: null, kind: "note", mime: null, sidecar_path: null, snippet: "needle", location: null };
const hitsAnswer = (count: number) => () =>
  Promise.resolve({ kind: "ready", value: { kind: "hits", items: Array.from({ length: count }, (_, i) => ({ ...hit, path: `${i}.md` })) } });
const other = (kind: string) => () => Promise.resolve({ kind: "ready", value: { kind } });

let wrapper: VueWrapper;
const find = (id: string) => wrapper.find(`[data-testid="${id}"]`);
const line = () => find("search-online-only");
const show = () => find("search-online-only-show");
const settle = async () => {
  for (let i = 0; i < 4; i += 1) await flushPromises();
};
async function status(notLocal?: number): Promise<void> {
  const payload = { vault_id: "v1", state: { kind: "ready", note_count: 1 }, ...(notLocal === undefined ? {} : { not_local: notLocal }) };
  handlers.get("index://status")?.forEach((h) => h({ payload }));
  await settle();
}
async function openSearch(): Promise<void> {
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "F", code: "KeyF", ctrlKey: true, shiftKey: true }));
  await settle();
}
async function search(query: string): Promise<void> {
  const input = find("search-input");
  await input.setValue(query);
  await input.trigger("keydown", { key: "Enter" });
  await settle();
}
async function openList(): Promise<void> {
  (show().element as HTMLElement).focus();
  await show().trigger("click");
  await settle();
  expect(document.activeElement).toBe(find("not-local-panel").element);
}
async function escape(): Promise<void> {
  await find("not-local-panel").trigger("keydown", { key: "Escape" });
  await settle();
  expect(find("not-local-panel").exists()).toBe(false);
}
async function closeSearchPanel(): Promise<void> {
  // The panel's own `close`, sent without moving focus: by keys or pointer, leaving the list closes it first.
  wrapper.findComponent({ name: "SearchPanel" }).vm.$emit("close");
  await settle();
}

beforeEach(async () => {
  handlers.clear();
  calls.length = 0;
  answer = hitsAnswer(1);
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open: null, exit_after_ready: false } as never;
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await settle();
  await openSearch();
});
afterEach(() => {
  wrapper.unmount();
  document.body.innerHTML = "";
});

describe("App: what search does not look inside (#403)", () => {
  it.each([
    [1, "Search does not look inside 1 online-only file.", "Show it"],
    [2, "Search does not look inside 2 online-only files.", "Show them"],
  ])("says it under the hits for %i, the button described by the sentence", async (count, sentence, button) => {
    await status(count);
    await search("needle");
    expect(line().find("span").text()).toBe(sentence);
    expect(show().text()).toBe(button);
    expect(line().element.textContent!.replace(/\s+/g, " ").trim()).toBe(`${sentence} ${button}`);
    expect(wrapper.find(`#${show().attributes("aria-describedby")}`).text()).toBe(sentence);
    expect(line().attributes("role")).toBeUndefined();
    expect(line().attributes("aria-live")).toBeUndefined();
  });

  it.each([
    ["zero", 0],
    ["absent, as on Linux", undefined],
  ])("says nothing when the count is %s", async (_name, count) => {
    await status(count);
    await search("needle");
    expect(find("search-results").exists()).toBe(true);
    expect(line().exists()).toBe(false);
  });

  it("comes after the hits and Load more", async () => {
    await status(3);
    answer = hitsAnswer(50);
    await search("needle");
    expect(find("search-more").element.nextElementSibling).toBe(line().element);
    expect(line().element.nextElementSibling).toBeNull();
  });

  it("comes under the no-matches message, which keeps its words", async () => {
    await status(1);
    answer = hitsAnswer(0);
    await search("nothing");
    expect(find("search-none").text()).toBe("No matches for “nothing”");
    expect(find("search-none").element.nextElementSibling).toBe(line().element);
  });

  it("shows with a filtered search", async () => {
    await status(1);
    await search("needle [status:open]");
    expect(line().exists()).toBe(true);
  });

  it.each([
    ["before a search has run", null],
    ["while one is running", () => new Promise(() => {})],
    ["when it failed", () => Promise.reject({ kind: "io" })],
    ["while the index is being built", () => Promise.resolve({ kind: "not_ready", state: { kind: "opening" } })],
    ["when the backend refused the query", other("too_many_property_terms")],
    ["when there was nothing to search for", other("nothing_to_search")],
    ["when the backend found an unbalanced quote", other("unbalanced_quote")],
  ])("says nothing %s", async (_name, reply) => {
    await status(2);
    if (reply) {
      answer = reply as () => Promise<unknown>;
      await search("needle");
    }
    expect(line().exists()).toBe(false);
  });

  it("follows the count with no new search", async () => {
    await search("needle");
    const searches = () => calls.filter((c) => c === "search").length;
    const before = searches();
    expect(line().exists()).toBe(false);
    await status(1);
    expect(show().text()).toBe("Show it");
    await status(4);
    expect(line().find("span").text()).toBe("Search does not look inside 4 online-only files.");
    await status(0);
    expect(line().exists()).toBe(false);
    expect(searches()).toBe(before);
  });

  it("opens the online-only list, photos and videos included, and downloads nothing", async () => {
    await status(2);
    await search("needle");
    await openList();
    expect(wrapper.findAll('[data-testid="not-local-path"]').map((row) => row.text())).toEqual(["holiday.jpg", "clip.mp4"]);
    expect(line().find("span").text()).toContain("2 online-only files");
    expect(calls).not.toContain("hydrate");
  });

  it.each(["Escape", "the close button"])("returns focus to its button on %s", async (how) => {
    await status(2);
    await search("needle");
    await openList();
    if (how === "Escape") await escape();
    else {
      await find("not-local-close").trigger("click");
      await settle();
    }
    expect(document.activeElement).toBe(show().element);
  });

  it("returns focus to the search field when the button has gone", async () => {
    await status(2);
    await search("needle");
    await openList();
    await status(0);
    expect(show().exists()).toBe(false);
    await escape();
    expect(document.activeElement).toBe(find("search-input").element);
  });

  it("returns focus to the strip button when the search panel has closed", async () => {
    await status(2);
    await search("needle");
    await openList();
    await closeSearchPanel();
    expect(find("search-panel").exists()).toBe(false);
    await escape();
    expect(document.activeElement).toBe(find("not-local-count").element);
  });

  it("falls back as the strip does when its button has gone too", async () => {
    await status(2);
    await search("needle");
    await openList();
    await closeSearchPanel();
    await status(0);
    expect(find("not-local-count").exists()).toBe(false);
    await escape();
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement?.closest("main.workspace")).not.toBeNull();
  });

  it("leaves focus on the strip button when that closes a list opened from here", async () => {
    await status(2);
    await search("needle");
    await openList();
    const strip = find("not-local-count");
    (strip.element as HTMLElement).focus();
    await strip.trigger("click");
    await settle();
    expect(find("not-local-panel").exists()).toBe(false);
    expect(document.activeElement).toBe(strip.element);
  });

  it("returns focus to the strip button when the list was opened there, after it was opened from here", async () => {
    await status(2);
    await search("needle");
    await openList();
    await escape();
    const strip = find("not-local-count");
    (strip.element as HTMLElement).focus();
    await strip.trigger("click");
    await settle();
    await escape();
    expect(document.activeElement).toBe(strip.element);
  });
});
