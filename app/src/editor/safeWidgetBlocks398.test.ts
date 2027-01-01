// #398 joined to #439 and #448: a table draws its cells and links through other modules. One of them that throws
// leaves the table showing its source, and nothing throws out of the draw (NFR-REL-01, FR-EDT-02).

import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it, vi } from "vitest";

import { blockWidgetsExtension } from "@/editor/blockWidgets";
import { followExtensions, type FollowHost } from "@/editor/follow";
import { seratMarkdown } from "@/editor/markdownLanguage";

vi.mock("@/editor/address", async (original) => {
  const real = await original<typeof import("@/editor/address")>();
  return {
    ...real,
    addressTooltip: (href: string) => {
      if (href.includes("hint.example")) throw new URIError("stub, #398");
      return real.addressTooltip(href);
    },
  };
});

vi.mock("@/editor/follow", async (original) => {
  const real = await original<typeof import("@/editor/follow")>();
  return {
    ...real,
    widgetLink: (...args: Parameters<typeof real.widgetLink>) => {
      if (args[4].includes("BOOMLINK")) throw new URIError("stub, #398");
      return real.widgetLink(...args);
    },
  };
});

vi.mock("@/editor/widgetInline", async (original) => {
  const real = await original<typeof import("@/editor/widgetInline")>();
  return {
    ...real,
    appendInline: (...args: Parameters<typeof real.appendInline>) => {
      if (args[1].includes("BOOMCELL")) throw new RangeError("stub, #398");
      real.appendInline(...args);
    },
  };
});

Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;

const host: FollowHost = {
  mac: false,
  getPath: () => "a.md",
  resolve: () => Promise.resolve([]),
  follow: () => undefined,
  focused: () => undefined,
};

let view: EditorView | null = null;
afterEach(() => {
  view?.destroy();
  view = null;
  vi.restoreAllMocks();
});

const shown = (block: string) => {
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  view = new EditorView({
    parent: document.body,
    state: EditorState.create({ doc: `first\n\n${block}\n`, extensions: [seratMarkdown(), blockWidgetsExtension(), followExtensions(host)] }),
  });
  return view.contentDOM;
};

describe("a table drawn through the other modules", () => {
  it.each([
    ["a formatted cell that throws", "| a |\n| - |\n| **BOOMCELL** |"],
    ["a link that throws", "| a |\n| - |\n| [w](https://ok.example/BOOMLINK) |"],
    ["a formatted link label that throws", "| a |\n| - |\n| [**w**](https://ok.example/BOOMLINK) |"],
  ])("%s: the source is shown", (_name, block) => {
    const content = shown(block);
    expect(content.querySelector(".serat-undrawn")?.textContent).toBe(block);
    view!.dispatch({ changes: { from: 0, insert: "Z" }, selection: { anchor: 1 } });
    expect(view!.state.doc.line(1).text).toBe("Zfirst");
  });

  it("a link hint that throws costs the hint only (#440): the table is drawn", () => {
    const content = shown("| a |\n| - |\n| [w](https://hint.example/) |");
    expect(content.querySelector("table a")?.textContent).toBe("w");
    expect(content.querySelector("table a")?.getAttribute("title")).toBeNull();
    expect(content.querySelector(".serat-undrawn")).toBeNull();
  });

  it("of more than 100 rows: a row that cannot be drawn shows its cells' source, and the table stands (#458)", () => {
    const rows = Array.from({ length: 150 }, (_, i) => (i === 3 || i === 5 ? `| **BOOMCELL** ${i} | x |` : `| **r${i}** | x |`));
    const content = shown(["| a | b |", "| - | - |", ...rows].join("\n"));
    expect(content.querySelector(".serat-undrawn")).toBeNull();
    const table = content.querySelector("table.serat-table-widget")!;
    expect(table.querySelector('tr[aria-rowindex="5"] td')?.textContent).toBe("**BOOMCELL** 3");
    expect(table.querySelector('tr[aria-rowindex="2"] strong')?.textContent).toBe("r0");
    expect(console.warn).toHaveBeenCalledTimes(1);
  });

  it("draws the table when nothing throws", () => {
    const content = shown("| a |\n| - |\n| [w](https://ok.example/) |");
    expect(content.querySelector("table a")?.textContent).toBe("w");
    expect(content.querySelector(".serat-undrawn")).toBeNull();
  });
});
