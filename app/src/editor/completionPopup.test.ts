// #249 (NFR-USE-02, NFR-USE-03): the completion popup takes the theme's roles. CodeMirror's own tooltip ground is
// light in both themes while the text inherits the theme's, so the override must match the popup it builds.

import { autocompletion, startCompletion } from "@codemirror/autocomplete";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";

// Read from disk: vitest stubs a `?raw` CSS import with an empty string.
const CSS = readFileSync(join(__dirname, "livePreviewSupplement.css"), "utf8");
const SELECTOR = ".cm-editor .cm-tooltip.cm-tooltip-autocomplete";

describe("completion popup", () => {
  it("has an overlay ground, primary text and a hairline border", () => {
    const body = CSS.slice(CSS.indexOf(`${SELECTOR} {`)).split("}")[0];
    expect(body).toContain("background: var(--serat-surface-overlay);");
    expect(body).toContain("color: var(--serat-text-primary);");
    expect(body).toContain("border: 1px solid var(--serat-border-hairline);");
  });

  it("is what the override's selector matches", async () => {
    const view = new EditorView({
      parent: document.body,
      state: EditorState.create({
        extensions: [autocompletion({ override: [(c) => ({ from: c.pos, options: [{ label: "Note" }] })] })],
      }),
    });
    startCompletion(view);
    await vi.waitFor(() => expect(document.querySelector(SELECTOR)).not.toBeNull());
    view.destroy();
  });
});
