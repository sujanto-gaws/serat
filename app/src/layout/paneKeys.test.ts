// The pane keys (#418; NFR-USE-01; architecture.md §9.3): neither chord means anything in the editor, on any
// platform, so the global commands that take them shadow nothing.

import { describe, expect, it } from "vitest";

import { createEditorCommandRegistry } from "@/editor/codemirrorSetup";
import { normaliseChord } from "@/editor/commands";

describe.each(["mac", "win", "linux"] as const)("the editor's keymap on %s", (platform) => {
  it("binds neither Mod-b nor Mod-.", () => {
    const handlers = { save: () => true, toggleLivePreview: () => true, followLink: () => true, focusQuery: () => true };
    const bound = createEditorCommandRegistry(handlers, platform)
      .list()
      .flatMap((command) => (command.defaultBinding ? [normaliseChord(command.defaultBinding, platform)] : []));
    expect(bound.length).toBeGreaterThan(20);
    for (const chord of ["Mod-b", "Mod-."]) expect(bound).not.toContain(normaliseChord(chord, platform));
  });
});
