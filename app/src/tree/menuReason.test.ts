// file-tree.md, "Why a menu item is greyed" (#427; NFR-USE-01, FR-NAV-06): trying a greyed item says why, on
// screen. Its place and size are strip-layout.spec.ts's.

import { mount } from "@vue/test-utils";
import { nextTick } from "vue";
import { describe, expect, it } from "vitest";

import TreeContextMenu from "./TreeContextMenu.vue";

const items = [
  { id: "new-note", label: "New note here", enabled: true },
  { id: "rename", label: "Rename", enabled: false, reason: "Why not rename." },
  { id: "trash", label: "Move to trash", enabled: false, reason: "Why not trash." },
];

const open = () => mount(TreeContextMenu, { props: { items, x: 1, y: 1, label: "Actions" }, attachTo: document.body });

describe("a greyed menu item", () => {
  it.each(["Enter", " ", "click"])("shows its reason on %s and leaves the menu open", async (how) => {
    const menu = open();
    const line = () => menu.get('[role="status"]').text();
    expect(line()).toBe("");
    if (how === "click") await menu.get('[data-item="rename"]').trigger("click");
    else {
      await menu.trigger("keydown", { key: "ArrowDown" });
      await menu.trigger("keydown", { key: how });
    }
    await nextTick();
    expect(line()).toBe("Why not rename.");
    expect(menu.emitted()).not.toHaveProperty("select");
    expect(menu.emitted()).not.toHaveProperty("close");
    // The tooltip and the accessible description stay.
    expect(menu.get('[data-item="rename"]').attributes("title")).toBe("Why not rename.");
    expect(menu.get('[data-item="rename"]').attributes("aria-description")).toBe("Why not rename.");
    menu.unmount();
  });

  it("takes its line away when another item is moved to, by key or pointer", async () => {
    const menu = open();
    const line = () => menu.get('[role="status"]').text();
    await menu.get('[data-item="rename"]').trigger("click");
    await nextTick();
    await menu.get('[data-item="rename"]').trigger("mousemove");
    expect(line(), "the same item").toBe("Why not rename.");
    await menu.get('[data-item="trash"]').trigger("mousemove");
    expect(line()).toBe("");
    await menu.trigger("keydown", { key: "Enter" });
    await nextTick();
    expect(line()).toBe("Why not trash.");
    await menu.trigger("keydown", { key: "Home" });
    expect(line()).toBe("");
    menu.unmount();
  });
});

// The second press of a double click runs nothing (#429). A click with no count is one made by a script or by
// assistive technology, and runs.
describe("a click's count", () => {
  it.each([
    [0, [["new-note"]]],
    [2, undefined],
  ])("detail %i on an enabled item", async (detail, selected) => {
    const menu = open();
    // `trigger` cannot set `detail`, which is read-only once the event is made.
    menu.get('[data-item="new-note"]').element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail }));
    expect(menu.emitted("select")).toEqual(selected);
    menu.unmount();
  });
});
