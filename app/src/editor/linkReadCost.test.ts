// NFR-PRF-02 (#414, #415): a keystroke reads the links that are drawn, not those of the whole note.
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { describe, expect, it, vi } from "vitest";

import { LinkResolver } from "@/editor/linkResolver";
import { linkExtensions } from "@/editor/links";
import { refreshLinks } from "@/editor/linkState";
import { readLink } from "@/editor/linkText";
import { seratMarkdown } from "@/editor/markdownLanguage";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

vi.mock("@/editor/linkText", async (original) => {
  const real = await original<typeof import("@/editor/linkText")>();
  return { ...real, readLink: vi.fn(real.readLink) };
});

// jsdom has no layout.
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;

describe("links in a long note", () => {
  it("are not read by a keystroke, and a redraw reads only those drawn", () => {
    const lines = 5000;
    const doc = Array.from({ length: lines }, (_, i) => `line ${i} [[note ${i}\\|n]]`).join("\n");
    const ipc = {} as LinkIpcAdapter;
    const view = new EditorView({
      parent: document.body,
      state: EditorState.create({
        doc,
        extensions: [seratMarkdown(), linkExtensions({ ipc, resolver: new LinkResolver(ipc), getSourcePath: () => null })],
      }),
    });
    vi.mocked(readLink).mockClear();
    view.dispatch({ changes: { from: 0, insert: "x" } });
    const typing = vi.mocked(readLink).mock.calls.length;
    view.dispatch({ effects: refreshLinks.of(null) });
    const read = vi.mocked(readLink).mock.calls.length;
    const drawn = view.visibleRanges.reduce(
      (n, { from, to }) => n + view.state.doc.lineAt(to).number - view.state.doc.lineAt(from).number + 1,
      0,
    );
    view.destroy();
    expect(typing).toBe(0);
    expect(drawn).toBeLessThan(lines / 10);
    expect(read).toBeGreaterThan(0);
    expect(read).toBeLessThanOrEqual(drawn);
  });
});
