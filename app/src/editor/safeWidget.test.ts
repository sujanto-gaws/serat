// #398 (NFR-REL-01, FR-EDT-02): no widget of the editor may throw while it draws. CodeMirror draws in its own
// measure step too, where a throw leaves the view half built and typed text goes elsewhere in the note.

import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it, vi } from "vitest";

import { SafeWidget } from "@/editor/safeWidget";

describe("the widgets of the editor", () => {
  it("are all drawn through SafeWidget", () => {
    const src = resolve(__dirname, "..");
    const files = (readdirSync(src, { recursive: true }) as string[])
      .map((f) => f.replaceAll("\\", "/"))
      .filter((f) => /\.(ts|vue)$/.test(f) && !/\.test\./.test(f));
    const read = (f: string) => readFileSync(resolve(src, f), "utf8");
    const plain = files.filter((f) => f !== "editor/safeWidget.ts" && /extends\s+WidgetType\b|new\s+WidgetType\b/.test(read(f)));
    expect(plain).toEqual([]);
    const widgets = files.flatMap((f) => [...read(f).matchAll(/class (\w+) extends SafeWidget\b/g)].map((m) => m[1]));
    expect(widgets.length).toBeGreaterThanOrEqual(6);
    // None takes the guarded methods back.
    for (const f of files.filter((f) => f !== "editor/safeWidget.ts" && /extends SafeWidget\b/.test(read(f)))) {
      expect(read(f), f).not.toMatch(/^\s+(override\s+)?(toDOM|updateDOM|destroy)\(dom: HTMLElement|^\s+(override\s+)?(toDOM|updateDOM)\(/m);
    }
  });

  class Broken extends SafeWidget {
    protected get asText(): string {
      return "| a |\n| - |";
    }
    protected draw(): HTMLElement {
      throw new Error("stub, #398");
    }
    protected override redraw(): boolean {
      throw new Error("stub, #398");
    }
    protected override release(): void {
      throw new Error("stub, #398");
    }
  }

  it("show their source when they cannot be drawn, and throw nothing", () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const widget = new Broken();
    const dom = widget.toDOM();
    expect(dom.textContent).toBe("| a |\n| - |");
    expect(widget.updateDOM(dom)).toBe(false);
    expect(widget.updateDOM(document.createElement("div"))).toBe(false);
    expect(() => widget.destroy(dom)).not.toThrow();
    vi.restoreAllMocks();
  });
});
