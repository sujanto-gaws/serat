// NFR-USE-01 (#407; index-state-copy.md, "The strip when crowded", Panels). jsdom lays nothing out, so the
// boxes are given: this checks the arithmetic and when it is redone, not the rendering.

import { mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { defineComponent, nextTick, ref } from "vue";

import { usePanelPlacement } from "@/strip/panelPlacement";

const Host = defineComponent({
  setup() {
    const open = ref(false);
    const button = ref<HTMLElement | null>(null);
    const panel = ref<HTMLElement | null>(null);
    usePanelPlacement(() => open.value, button, panel);
    return { open, button, panel };
  },
  template: `<footer class="statusbar"><button ref="button">fact</button><div v-if="open" ref="panel">lines</div></footer>`,
});

const rect = (left: number, top: number) => ({ left, top }) as DOMRect;

/** Opens the panel in a window of the given size, with the button at `left`, the strip's top at `top`. */
async function opened(left: number, top: number, width = 1280, height = 720, panelWidth = 440) {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return this.tagName === "BUTTON" ? rect(left, top) : rect(0, top);
  });
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(panelWidth);
  vi.spyOn(document.documentElement, "clientWidth", "get").mockReturnValue(width);
  vi.stubGlobal("innerHeight", height);
  const wrapper = mount(Host, { attachTo: document.body });
  wrapper.vm.open = true;
  await nextTick();
  const style = () => (wrapper.find("div").element as HTMLElement).style;
  return { wrapper, value: (name: string) => style().getPropertyValue(`--panel-${name}`) };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("usePanelPlacement", () => {
  it("opens at the button's left edge, 6px above the strip, capped to the room less 8px", async () => {
    const { wrapper, value } = await opened(100, 690);
    expect([value("left"), value("bottom"), value("room")]).toEqual(["100px", "36px", "676px"]);
    wrapper.unmount();
  });

  it.each([
    [600, "272px"], // would end past the window: moved left to 8px from its right edge
    [2, "8px"],
  ])("keeps a panel of a button at %ipx inside a 720px window", async (left, expected) => {
    const { wrapper, value } = await opened(left, 690, 720);
    expect(value("left")).toBe(expected);
    wrapper.unmount();
  });

  it("is placed again when the strip changes size, as when it gains a line, and lets go once closed", async () => {
    let changed: () => void = () => {};
    const observed: Element[] = [];
    const disconnect = vi.fn();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: () => void) {
          changed = callback;
        }
        observe(element: Element): void {
          observed.push(element);
        }
        disconnect = disconnect;
      },
    );
    const { wrapper, value } = await opened(100, 690);
    expect(observed).toEqual([wrapper.element]);

    vi.mocked(HTMLElement.prototype.getBoundingClientRect).mockReturnValue(rect(100, 666));
    changed();
    expect([value("bottom"), value("room")]).toEqual(["60px", "652px"]);

    expect(disconnect).not.toHaveBeenCalled();
    wrapper.vm.open = false;
    await nextTick();
    expect(disconnect).toHaveBeenCalledOnce();
    wrapper.unmount();
  });

  it("is placed again when the window changes size, and no longer once closed", async () => {
    const { wrapper, value } = await opened(100, 690);
    vi.stubGlobal("innerHeight", 900);
    window.dispatchEvent(new Event("resize"));
    expect(value("bottom")).toBe("216px");

    const removed = vi.spyOn(window, "removeEventListener");
    wrapper.vm.open = false;
    await nextTick();
    expect(removed).toHaveBeenCalledWith("resize", expect.any(Function));
    wrapper.unmount();
  });
});
