// A long drawn table draws only some of its rows (#458; editor.md, "Large tables"). jsdom lays nothing out: which
// rows stand at a place, the held widths and the reader's place are in bench/editor-latency/tests/large-table.spec.ts.
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import { longestRows, OVERSCAN, rowsBetween, shownLength } from "@/editor/tableWindow";

let wrapper: ReturnType<typeof mount> | null = null;
async function draw(rows: number): Promise<HTMLTableElement> {
  wrapper = mount(CodeMirrorEditor, { attachTo: document.body });
  await flushPromises();
  const note = `start\n\n| a | b |\n|---|---|\n${Array.from({ length: rows }, (_, i) => `| **r${i}** | [[N${i}]] |`).join("\n")}\n\nend`;
  const view = (wrapper.vm as any).view ?? (wrapper.element.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-content") as any).cmTile.root.view;
  view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: note }, selection: { anchor: 0 } });
  await flushPromises();
  return wrapper.element.querySelector(".cm-editor-host")!.shadowRoot!.querySelector("table.serat-table-widget")!;
}

afterEach(() => {
  wrapper?.unmount();
  wrapper = null;
  document.body.innerHTML = "";
});

describe("large tables", () => {
  it("a table of 100 body rows is drawn whole, with no spacer", async () => {
    const table = await draw(100);
    expect(table.tBodies[0]!.rows).toHaveLength(100);
    expect(table.querySelector(".serat-table-spacer")).toBeNull();
    expect(table.hasAttribute("aria-rowcount")).toBe(false);
  });

  it("a table of 101 is not, and says how many rows it has and which are drawn", async () => {
    const table = await draw(101);
    const rows = [...table.querySelectorAll("tbody tr[aria-rowindex]")];
    expect(rows.length).toBeLessThan(60);
    expect(rows.length).toBeGreaterThan(0);
    expect(table.getAttribute("aria-rowcount")).toBe("102");
    expect(table.querySelector("thead tr")!.getAttribute("aria-rowindex")).toBe("1");
    expect(rows[0]!.getAttribute("aria-rowindex")).toBe("2");
    expect(rows[0]!.querySelector("strong")!.textContent).toBe("r0");
    const spacers = [...table.querySelectorAll(".serat-table-spacer")];
    expect(spacers).toHaveLength(1);
    expect(spacers[0]!.getAttribute("aria-hidden")).toBe("true");
  });

  it("picks the rows at a place, with a few beyond each edge", () => {
    const at = (top: number, bottom: number) => rowsBetween(500, () => 10, top, bottom);
    expect(at(0, 100)).toEqual([0, 10 + OVERSCAN]);
    expect(at(1000, 1100)).toEqual([100 - OVERSCAN, 110 + OVERSCAN]);
    expect(at(-900, -800)).toEqual([0, 1 + OVERSCAN]);
    expect(at(9000, 9100)).toEqual([499 - OVERSCAN, 500]);
  });

  it("sizes each column by the cells that show the most, not by what is longest in the source", () => {
    expect(shownLength("[[A very long target\\|b]] **c**")).toBe(3);
    expect(shownLength("[x](https://a.example/long)")).toBe(1);
    const rows = [["a", "[[long-target-name\\|z]]"], ["abcdef", "plain text"], ["ab", "q"], ["abc", ""]];
    expect(longestRows(rows, 2)).toEqual([["abcdef", "plain text"], ["abc", "[[long-target-name\\|z]]"], ["ab", "q"]]);
  });
});
