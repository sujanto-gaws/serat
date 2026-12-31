// The settings notice in the strip (index-state-copy.md "Settings problems"; NFR-USE-03, task #263).

import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";

import SettingsNotice from "./SettingsNotice.vue";

const two = [
  { key: "ui.theme", found: '"sepia"', replaced_with: "system" },
  { key: "window.width", found: '"wide"', replaced_with: "1280" },
];
const at = (id: string) => `[data-testid="${id}"]`;

afterEach(() => {
  document.body.innerHTML = "";
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("SettingsNotice", () => {
  it("renders the line, lists key and replacement, and dismisses", async () => {
    const wrapper = mount(SettingsNotice, { props: { problems: two }, attachTo: document.body });
    await flushPromises();
    const line = wrapper.find(at("settings-problems"));
    expect(line.text()).toBe("Settings: 2 values were invalid and replaced");
    expect(wrapper.find(at("settings-live")).text()).toBe(line.text());
    expect(wrapper.find(at("settings-panel")).exists()).toBe(false);

    await line.trigger("click");
    expect(line.attributes("aria-expanded")).toBe("true");
    const rows = wrapper.findAll("li").map((li) => li.text().replace(/\s+/g, " "));
    expect(rows).toEqual(['ui.theme: "sepia" → system', 'window.width: "wide" → 1280']);

    await line.trigger("keydown", { key: "Escape" });
    expect(wrapper.find(at("settings-panel")).exists()).toBe(false);

    await wrapper.find(at("settings-dismiss")).trigger("click");
    expect(wrapper.find(at("settings-problems")).exists()).toBe(false);
    expect(wrapper.emitted("focus-fallback")).toHaveLength(1);
    wrapper.unmount();
  });

  it("says one value in the singular, and says when the whole file was unusable", () => {
    const one = mount(SettingsNotice, { props: { problems: two.slice(0, 1) } });
    expect(one.find(at("settings-problems")).text()).toBe("Settings: 1 value was invalid and replaced");
    const whole = mount(SettingsNotice, { props: { problems: [{ key: "", found: "x", replaced_with: "the defaults" }] } });
    expect(whole.find(at("settings-problems")).text()).toBe("Settings: the file could not be used, so defaults are in effect");
  });

  it("shows the whole-file reason in its row", async () => {
    const problems = [{ key: "", found: "TOML parse error at line 1", replaced_with: "the defaults" }];
    const wrapper = mount(SettingsNotice, { props: { problems } });
    await wrapper.find(at("settings-problems")).trigger("click");
    expect(wrapper.find("li").text().replace(/\s+/g, " ")).toBe("settings file: TOML parse error at line 1 → the defaults");
  });

  it("renders nothing without problems", () => {
    const wrapper = mount(SettingsNotice, { props: { problems: [] } });
    expect(wrapper.find("button").exists()).toBe(false);
  });

  it("lets go of what placed the panel when dismissed with the panel open (#407)", async () => {
    // One entry an observer made: the panel is watched for its place and for its overflow (#417).
    const observers: Array<{ observe: ReturnType<typeof vi.fn>; disconnect: ReturnType<typeof vi.fn> }> = [];
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe = vi.fn();
        disconnect = vi.fn();
        constructor() {
          observers.push(this);
        }
      },
    );
    const added = vi.spyOn(window, "addEventListener");
    const removed = vi.spyOn(window, "removeEventListener");
    const strip = document.body.appendChild(document.createElement("footer"));
    strip.className = "statusbar";
    const wrapper = mount(SettingsNotice, { props: { problems: two }, attachTo: strip });
    await wrapper.find(at("settings-problems")).trigger("click");
    const placed = added.mock.calls.find(([type]) => type === "resize")![1];
    expect(observers.some((o) => o.observe.mock.calls.some(([target]) => target === strip))).toBe(true);
    expect(observers).toHaveLength(2);

    removed.mockClear(); // opening lets go of an earlier placement first, which is not what is asked about
    await wrapper.find(at("settings-dismiss")).trigger("click");
    await flushPromises();
    expect(removed).toHaveBeenCalledWith("resize", placed);
    for (const o of observers) expect(o.disconnect).toHaveBeenCalledOnce();
    wrapper.unmount();
  });
});
