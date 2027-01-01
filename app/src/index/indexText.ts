// Copy for an unavailable index and for the panes that need one: docs/03-design/ui/index-state-copy.md,
// "Index unavailable" (#394; FR-VLT-04, NFR-REL-01, NFR-USE-01). The words are the ruling's.

import type { BehindCause } from "@/index/behind";
import type { IndexState } from "@/ipc/generated/IndexState";

export const SEARCH_IS_OFF = "Search is off; your notes are not affected";
export const SEARCH_STILL_OFF = "Search is still off; your notes are not affected";
/** Below `layout.breakpoint-compact`. */
export const SEARCH_OFF_SHORT = "Search off";
export const WHAT_TO_DO = "What to do";
export const TRY_AGAIN = "Try again";
export const TRYING_AGAIN = "Trying again\u2026";
export const TRYING_SPOKEN = "Trying the search index again.";

export const TRIED_AGAIN = "Tried again, and the index still could not be opened.";
export const PANEL_BODY =
  "Search, backlinks and query blocks are not working, because Serat could not open or build its index, a copy it makes from your notes.";
export const PANEL_ADVICE =
  "Another program may be holding the index, such as a virus scanner, a backup tool or a second Serat. Close it, or check that the vault folder is there and can be written to, and that the disk has room. Then try again. If the details ask you to open the vault again, do that instead.";

const WAITING: Record<string, string> = {
  index_held_by_another_process: "Waiting for another Serat session. See the status bar.",
  previous_index_still_closing: "Waiting for the previous session to finish. See the status bar.",
};

/** What a pane says in place of its list when the index is not there to read (*Panes and query blocks*). `null`:
 * the index is ready, or nothing has been heard of it, and the pane goes by the reply to its own read. */
export function paneLine(state: IndexState | null | undefined, off: string, building: string): string | null {
  if (!state || state.kind === "ready") return null;
  if (state.kind === "unavailable") return off;
  const reason = state.kind === "opening" ? state.reason : null;
  return typeof reason === "string" && Object.hasOwn(WAITING, reason) ? WAITING[reason] : building;
}

// "Search is behind" (#423; FR-NAV-02, FR-VLT-04, NFR-USE-01, NFR-REL-01).
/** The strip's words. */
export const SEARCH_IS_BEHIND = "Search is behind";
/** The panel's heading, and the description and `title` of the strip's button. */
export const SEARCH_MAY_MISS = "Search may miss some changes";
/** In the strip's place for both, below `layout.breakpoint-compact` and while a `not saved` line stands. */
export const SEARCH_BEHIND_SHORT = "Search behind";
export const BEHIND_SPOKEN = "Search may miss some changes.";
export const CAUGHT_UP_SPOKEN = "Search has caught up.";
export const BEHIND_IN_SEARCH = "Some changes may be missing. See the status bar.";
export const BEHIND_BODY =
  "Search, backlinks and query blocks still work, but may show a note as it was before, or leave it out. Serat could not put every change into its index, a copy it makes from your notes.";
export const BEHIND_UNSAVED =
  "A note is not saved. See to that first, in the status bar, and do not close Serat before it is saved.";
export const BEHIND_CAUSE: Record<BehindCause, string> = {
  locked:
    "Another program is using the index, such as a virus scanner, a backup tool or a second Serat. Close it if you can. Serat catches up by itself when the index is free.",
  disk_full: "The disk is full. Make room, and Serat catches up by itself.",
  read_only: "Serat cannot write to the .serat folder in your vault. Once it can be written to, Serat catches up by itself.",
  other: "This may be one note or every change. If this stays, open the vault again. If it comes back, search may go on missing that change.",
};

/** The line about the notes while none is unsaved. Where writing is what fails, saving may fail too. */
export function behindSafeLine(cause: BehindCause): string {
  return cause === "disk_full" || cause === "read_only"
    ? "This does not harm the notes Serat has saved. Saving may fail too: if the status bar says a note is not saved, deal with that first."
    : "This does not harm your notes: the index is only a copy of them.";
}
