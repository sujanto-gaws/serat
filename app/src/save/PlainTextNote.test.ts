// #398 (NFR-REL-01, FR-EDT-02, NFR-USE-01; editor.md "A note shown as plain text").

import { flushPromises, mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";

import PlainTextNote from "@/save/PlainTextNote.vue";

const SPOKEN = "This note is shown as plain text. Typing and saving work.";

describe("the line for a note shown as plain text", () => {
  it("is a line with no button, said once for each note shown", async () => {
    const wrapper = mount(PlainTextNote, { props: { shown: false, opening: 1 } });
    const said = () => wrapper.get('[role="status"]').element.textContent;
    expect(wrapper.find('[data-testid="plain-text-note"]').exists()).toBe(false);
    await wrapper.setProps({ shown: true });
    await flushPromises();
    expect(wrapper.get('[data-testid="plain-text-note"]').attributes("title")).toBe(
      "this note is shown as plain text; typing and saving work",
    );
    expect(wrapper.find("button").exists()).toBe(false);
    expect(said()).toBe(SPOKEN);
    const node = wrapper.get('[role="status"]').element;
    await wrapper.setProps({ shown: false });
    await wrapper.setProps({ shown: true });
    await flushPromises();
    expect(said()).toBe(SPOKEN); // unchanged, so nothing is read again
    await wrapper.setProps({ shown: false, opening: 2 });
    await flushPromises();
    expect(said()).toBe("");
    await wrapper.setProps({ shown: true });
    await flushPromises();
    expect(said()).toBe(SPOKEN);
    expect(wrapper.get('[role="status"]').element).toBe(node); // always mounted
  });
});
