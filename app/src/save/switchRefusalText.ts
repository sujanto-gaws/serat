// Copy of a refused vault switch (docs/03-design/ui/screens/editor.md, "A refused vault switch"; FR-EDT-01,
// FR-VLT-01, NFR-REL-01, task #390). The words are the spec's, verbatim.

/** Why the open note is not saved, as the check that said so found it. */
export type NotSavedCause = "unwritable" | "conflict" | "comparing" | "deleted" | "deleted-typed" | "pending";

export const refusedLine = (name: string): string => `vault not switched: ${name} is not saved`;

export const REFUSED_GUIDANCE: Record<NotSavedCause, string> = {
  unwritable:
    "Serat could not save it. Fix the cause and save, or undo what you typed since it stopped saving, then open the vault again. If neither works, copy the text before closing Serat: closing discards it.",
  conflict: "Choose a version in the notice on the note, then open the vault again.",
  comparing:
    "It changed on disk, and Serat is still comparing the two. Wait a moment, then open the vault again. If this stays, copy the text before closing Serat: closing discards it.",
  deleted: "It was deleted on disk. Save to recreate it, or open another note to leave it. Then open the vault again.",
  "deleted-typed":
    "It was deleted on disk. Save to recreate it, then open the vault again. If it cannot be saved, copy the text before closing Serat: closing discards it.",
  pending: "It is not saved yet. Wait a moment, then open the vault again.",
};

export const SWITCH_WAITING = "Saving before switching vaults\u2026";
export const SWITCH_SAVED_LATE = "vault not switched: saving took too long. It is saved now, so try again.";
/** How long a switch waits on the editor before the strip says so. */
export const SWITCH_WAITING_AFTER_MS = 500;

// A save that hangs while the person opens another vault or another note (#441; editor.md, "A switch that waits
// for a save" and "Another note that waits for a save"). Paths are escaped by the caller.
export const WAIT_LINE_AFTER_MS = 2000;
const WAIT_IF_NEVER = "If the save never finishes, copy the text before closing Serat: closing discards it.";
export const STAY_IN_VAULT = "Stay in this vault";
export const STAY_ON_NOTE = "Stay on this note";
export const vaultWaitLine = (current: string): string => `vault not switched yet: still saving ${current}`;
export const VAULT_WAIT_WORDS = [
  "Serat saves this note before it opens another vault. The save has not finished, so you are still in this vault. If the note is on a removable drive or a network folder, check that it is connected.",
  WAIT_IF_NEVER,
];
export const vaultSavedNow = (current: string): string => `${current} is saved now. Choose Open vault\u2026 again to switch.`;
export const noteSaving = (current: string, next: string): string => `Saving ${current} before opening ${next}\u2026`;
export const noteWaitLine = (current: string, next: string): string => `${next} not opened yet: still saving ${current}`;
export const noteWaitWords = (current: string): string[] => [
  `Serat saves the note you are in before it opens another. The save has not finished, so ${current} is still open. If it is on a removable drive or a network folder, check that it is connected.`,
  WAIT_IF_NEVER,
];
export const noteSavedNow = (current: string, next: string): string => `${current} is saved now. Choose ${next} again to open it.`;
