/**
 * While the editor column shows something else in the note's place (components.md, "Where the document is"), no
 * command changes the note underneath (command-palette.md, "While something covers the note"; FR-EDT-03,
 * NFR-REL-01). The host says which cover is up; the palette and *Insert link* ask here what that stops, so that
 * no command carries the test itself and one added later is covered too.
 */
import type { Command } from "@/editor/commands";
import { TREE_INSERT_LINK_ID } from "@/tree/insertLinkCommand";

/** `compare`: the compare view. `replaced`: a viewer or the online-only pane. */
export type NoteCover = "compare" | "replaced";

export const COVER_REASON: Record<NoteCover, string> = { compare: "Close the compare view first", replaced: "Open a note first" };

export const COVER_INSERT_LINE: Record<NoteCover, string> = {
  compare: "Close the compare view to insert a link.",
  replaced: "Open a note first to insert a link.",
};

/** A command with only `run` works on the editor's view; *Save now* writes what is typed and changes no text. */
function changesNote(command: Command): boolean {
  if (command.id === TREE_INSERT_LINK_ID) return true;
  return !!command.run && !command.exec && command.id !== "editor.save";
}

/** Why `command` cannot run under `cover`; `null` when the cover does not stop it. */
export function coveredReason(command: Command, cover: NoteCover | null): string | null {
  return cover && changesNote(command) ? COVER_REASON[cover] : null;
}
