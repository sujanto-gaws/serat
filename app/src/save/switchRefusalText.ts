// Copy of a refused vault switch (docs/03-design/ui/screens/editor.md, "A refused vault switch"; FR-EDT-01,
// FR-VLT-01, NFR-REL-01, task #390). The words are the spec's, verbatim.

/** Why the open note is not saved, as the check that said so found it. */
export type NotSavedCause = "unwritable" | "conflict" | "deleted" | "deleted-typed" | "pending";

export const refusedLine = (name: string): string => `vault not switched: ${name} is not saved`;

export const REFUSED_GUIDANCE: Record<NotSavedCause, string> = {
  unwritable:
    "Serat could not save it. Fix the cause and save, or undo what you typed since it stopped saving, then open the vault again. If neither works, copy the text before closing Serat: closing discards it.",
  conflict: "Choose a version in the notice on the note, then open the vault again.",
  deleted: "It was deleted on disk. Save to recreate it, or open another note to leave it. Then open the vault again.",
  "deleted-typed":
    "It was deleted on disk. Save to recreate it, then open the vault again. If it cannot be saved, copy the text before closing Serat: closing discards it.",
  pending: "It is not saved yet. Wait a moment, then open the vault again.",
};

export const SWITCH_WAITING = "Saving before switching vaults\u2026";
export const SWITCH_SAVED_LATE = "vault not switched: saving took too long. It is saved now, so try again.";
/** How long a switch waits on the editor before the strip says so. */
export const SWITCH_WAITING_AFTER_MS = 500;
