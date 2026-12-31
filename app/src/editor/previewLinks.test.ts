// §9.3: a rendered link never navigates the webview, whatever button fires it.

import { mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

import { chunkMarkdownSource, renderMarkdownToFragment } from "@/editor/preview";
import Preview from "@/editor/Preview.vue";

vi.mock("@/editor/preview", async (original) => {
  const real = await original<typeof import("@/editor/preview")>();
  return { ...real, renderMarkdownToFragment: vi.fn(real.renderMarkdownToFragment) };
});

function mountWithAnchor(attrs: string) {
  const wrapper = mount(Preview, { props: { source: "" }, attachTo: document.body });
  const host = wrapper.get('[data-testid="serat-preview"]').element as HTMLElement;
  host.innerHTML = `<a href="https://example.com" ${attrs}>x</a>`;
  return { wrapper, anchor: host.querySelector("a")! };
}

describe("Preview link interception", () => {
  it("prevents the default of a middle-click (auxclick) and does not open the link", () => {
    const { wrapper, anchor } = mountWithAnchor('data-external="true"');
    const event = new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 1 });
    anchor.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(wrapper.emitted("external-link-click")).toBeUndefined();
    wrapper.unmount();
  });

  it("a primary click on an external link is prevented and emitted", () => {
    const { wrapper, anchor } = mountWithAnchor('data-external="true"');
    const event = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 });
    anchor.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(wrapper.emitted("external-link-click")).toEqual([["https://example.com"]]);
    wrapper.unmount();
  });
});

describe("#414 round 2: a part of a note that cannot be drawn", () => {
  it.each(["[x [^1] y](u)", "x^[see [^1] and [[a]]]"])("draws %s", async (source) => {
    await expect(renderMarkdownToFragment(source)).resolves.toBeDefined();
  });

  it("is shown as written, and the rest of the note is drawn", async () => {
    // By what the part holds, not by count: the component may render on its own as well.
    const real = vi.mocked(renderMarkdownToFragment).getMockImplementation()!;
    vi.mocked(renderMarkdownToFragment).mockImplementation((chunk, doc) =>
      chunk.startsWith("first") ? Promise.reject(new Error("no")) : real(chunk, doc),
    );
    // 200 lines to a part: the first holds every "first", the second only the link.
    const source = `${"first\n\n".repeat(100)}last [[b]]`;
    expect(chunkMarkdownSource(source).map((chunk) => chunk.startsWith("first"))).toEqual([true, false]);
    const wrapper = mount(Preview, { props: { source }, attachTo: document.body });
    await (wrapper.vm as unknown as { renderNow: () => Promise<void> }).renderNow();
    await vi.waitFor(() => expect(wrapper.find('[data-wikilink="b"]').exists()).toBe(true), { timeout: 10_000 });
    expect(wrapper.get("pre").text()).toContain("first");
    wrapper.unmount();
    vi.mocked(renderMarkdownToFragment).mockImplementation(real);
  }, 20_000);
});
