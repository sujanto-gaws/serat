// The not-saved line on the status strip (#374; screens/editor.md, "The not-saved line"; FR-EDT-01,
// NFR-REL-01, NFR-USE-02).

import { mount } from "@vue/test-utils";
import { afterEach, describe, expect, it } from "vitest";

import SaveFailureNotice from "@/save/SaveFailureNotice.vue";

const IO = 'not saved: {"kind":"io"}';
let mounted: Array<{ unmount(): void }> = [];
afterEach(() => {
  for (const w of mounted.splice(0)) w.unmount();
});
function strip(lost: string[], failures: string[]) {
  const wrapper = mount(SaveFailureNotice, { props: { lost, failures }, attachTo: document.body });
  mounted.push(wrapper);
  return wrapper;
}
const get = (w: ReturnType<typeof strip>, id: string) => w.get(`[data-testid="save-failure-${id}"]`);

describe("the not-saved line", () => {
  it("is absent with nothing to say", () => {
    expect(strip([], []).find("button").exists()).toBe(false);
  });

  it("shows the first line, a loss before anything, and counts the rest; every line is its description", () => {
    const w = strip(["a.md"], [IO, "not opened: x"]);
    const button = get(w, "toggle");
    expect(button.get(".save-failure-first").text()).toBe("last changes lost: a.md was not saved before its vault closed");
    expect(button.get(".save-failure-short").text()).toBe("Changes lost");
    expect(button.get(".save-failure-more").text()).toBe("and 2 more");
    expect(button.get(".save-failure-dot").attributes("aria-hidden")).toBe("true");
    const all = `last changes lost: a.md was not saved before its vault closed\n${IO}\nnot opened: x`;
    expect(button.attributes("title")).toBe(all);
    expect(w.get(`#${button.attributes("aria-describedby")}`).element.textContent).toBe(all);
  });

  it("says Not saved, and nothing of more, for one failure, which cannot be dismissed", async () => {
    const w = strip([], [IO]);
    expect(get(w, "toggle").get(".save-failure-short").text()).toBe("Not saved");
    expect(w.find(".save-failure-more").exists()).toBe(false);
    await get(w, "toggle").trigger("click");
    expect(get(w, "panel").isVisible()).toBe(true);
    expect(get(w, "panel").findAll("button")).toHaveLength(0);
  });

  it("closes on Esc, on a press outside and when focus leaves", async () => {
    const w = strip(["a.md"], []);
    const button = get(w, "toggle");
    const expanded = () => button.attributes("aria-expanded");
    await button.trigger("click");
    (get(w, "dismiss").element as HTMLElement).focus();
    await get(w, "dismiss").trigger("keydown", { key: "Escape" });
    expect(expanded()).toBe("false");
    expect(document.activeElement).toBe(button.element);
    await button.trigger("click");
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    await w.vm.$nextTick();
    expect(expanded()).toBe("false");
    await button.trigger("click");
    await button.trigger("focusout", { relatedTarget: document.body });
    expect(expanded()).toBe("false");
  });

  it("asks for the editor when Dismiss leaves nothing, and keeps focus when a line remains", async () => {
    const w = strip(["a.md"], []);
    await get(w, "toggle").trigger("click");
    (get(w, "dismiss").element as HTMLElement).focus();
    await get(w, "dismiss").trigger("click");
    expect(w.emitted("dismiss")).toHaveLength(1);
    await w.setProps({ lost: [] });
    await w.vm.$nextTick();
    expect(w.emitted("focus-editor")).toHaveLength(1);

    const other = strip(["a.md"], [IO]);
    await get(other, "toggle").trigger("click");
    (get(other, "dismiss").element as HTMLElement).focus();
    await get(other, "dismiss").trigger("click");
    await other.setProps({ lost: [] });
    expect(document.activeElement).toBe(get(other, "toggle").element);
    expect(other.emitted("focus-editor")).toBeUndefined();
  });
});
