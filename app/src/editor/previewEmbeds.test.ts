// What the split preview shows for `![[..]]` (task #452; FR-EDT-02, FR-EDT-03, FR-BIN-01; ADR-0004).

import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, describe, expect, it, vi } from "vitest";

const local = new Map<string, boolean>([["pics/p.png", true], ["pics/cloud.png", false], ["Note.md", true], ["Far.md", false]]);
const asked: string[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: { args?: { path: string } } = {}) => {
    if (cmd !== "asset_info") return new Promise(() => {});
    const path = raw.args!.path;
    asked.push(path);
    return Promise.resolve({ path, mime: "image/png", bytes: 5, viewable: true, sidecar_path: null, local: local.get(path) });
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));

const { default: Preview } = await import("@/editor/Preview.vue");
const { useHydrationStore } = await import("@/stores/hydration");

const FILES: Record<string, string> = { "p.png": "pics/p.png", "cloud.png": "pics/cloud.png", Note: "Note.md", Far: "Far.md" };

let wrapper: ReturnType<typeof mount>;
async function draw(source: string): Promise<HTMLElement> {
  setActivePinia(createPinia());
  asked.length = 0;
  const embeds = { host: { store: useHydrationStore(), open: () => undefined }, resolve: async (target: string) => FILES[target.split("#")[0]!] ?? null };
  wrapper = mount(Preview, { attachTo: document.body, props: { source, embeds, debounceMs: 0 } });
  await vi.waitFor(() => expect(wrapper.element.querySelector("p")).not.toBeNull());
  for (let i = 0; i < 6; i += 1) await flushPromises();
  return wrapper.element as HTMLElement;
}
const images = (el: Element) => [...el.querySelectorAll("img")].map((img) => [img.getAttribute("src"), img.getAttribute("width")]);

afterEach(() => {
  wrapper.unmount();
  document.body.innerHTML = "";
});

describe("embeds in the split preview", () => {
  it("an image is a plain <img> on the asset scheme, with its width, and nothing else is requested", async () => {
    const el = await draw("![[p.png]] and ![[p.png|40]]");
    expect(images(el)).toEqual([["serat-asset://localhost/pics/p.png", null], ["serat-asset://localhost/pics/p.png", "40"]]);
    expect(el.textContent).not.toContain("embed:");
  });

  it("an online-only image has its marker and no <img>", async () => {
    const el = await draw("![[cloud.png]]");
    expect(el.querySelector('[data-testid="online-embed"]')).not.toBeNull();
    expect(images(el)).toEqual([]);
    expect(asked).toEqual(["pics/cloud.png"]);
  });

  it("an image that is not found says so", async () => {
    const el = await draw("![[nothing.png]]");
    expect(el.textContent).toContain("[image not loaded: nothing.png]");
    expect(images(el)).toEqual([]);
  });

  it("an embedded note is a link that opens it, by its name or alias; its content is not shown", async () => {
    const el = await draw("![[Note]] ![[Note#Part|the part]]");
    const links = [...el.querySelectorAll("a")];
    expect(links.map((a) => a.textContent)).toEqual(["Note", "the part"]);
    for (const a of links) a.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, detail: 1 }));
    expect(wrapper.emitted("wikilink-click")).toEqual([["Note"], ["Note#Part"]]);
  });

  it("an online-only embedded note has its marker", async () => {
    const el = await draw("![[Far]]");
    expect(el.querySelector('[data-testid="online-embed"]')).not.toBeNull();
  });
});
