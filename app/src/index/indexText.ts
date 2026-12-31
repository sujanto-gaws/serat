// Copy for an unavailable index and for the panes that need one: docs/03-design/ui/index-state-copy.md,
// "Index unavailable" (#394; FR-VLT-04, NFR-REL-01, NFR-USE-01). The words are the ruling's.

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
