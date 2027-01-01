// What is spoken of an index that has fallen behind (index-state-copy.md, "Search is behind", *Spoken*; #423;
// NFR-USE-02). Pure, so that the rules are in one place:
// - The warning is spoken when the item comes on screen, unless it was less than five minutes ago.
// - A warning held back so is spoken when those five minutes end, once, unless one is still owed its answer. The
//   host keeps the timer, and drops it when the item goes or another vault opens.
// - "Search has caught up." only when `behind` goes from a `Ready` status with the item on screen, and the
//   warning is still unanswered. Leaving `Ready` drops the answer for good; the five minutes still run.
// - Under the vault folder's words (#399) the item is not there and nothing is spoken: an answer owed stays
//   owed, is dropped if `behind` goes meanwhile, and if it is still there afterwards it comes on screen again.
// - Another opening of a vault forgets both (`SILENT`, which a new index session takes).

import { BEHIND_SPOKEN, CAUGHT_UP_SPOKEN } from "@/index/indexText";

/** Spoken again only when this long has passed since it last was, so a lock that comes and goes does not
 * talk over the writing. */
export const BEHIND_QUIET_MS = 5 * 60_000;

export interface BehindSpeech {
  /** The live region's text. */
  text: string;
  /** The warning has been spoken and not yet answered by "caught up". */
  spoken: boolean;
  /** When an appearance was last spoken. */
  spokenAt: number | null;
}

export const SILENT: Readonly<BehindSpeech> = { text: "", spoken: false, spokenAt: null };

export function behindAppeared(speech: BehindSpeech, now: number): BehindSpeech {
  const speak = speech.spokenAt === null || now - speech.spokenAt >= BEHIND_QUIET_MS;
  return { text: speak ? BEHIND_SPOKEN : "", spoken: speak || speech.spoken, spokenAt: speak ? now : speech.spokenAt };
}

/** After `behindAppeared`: how long until the warning it held back is due, or `null` if none is held (it was
 * spoken, or an earlier one is still owed its answer). */
export function behindHeldFor(speech: BehindSpeech, now: number): number | null {
  return speech.spoken || speech.spokenAt === null ? null : speech.spokenAt + BEHIND_QUIET_MS - now;
}

/** The held warning, spoken now: it starts a new five minutes and is owed its answer like any other. */
export function behindDue(now: number): BehindSpeech {
  return { text: BEHIND_SPOKEN, spoken: true, spokenAt: now };
}

/** The item left the screen with `behind` still there: an answer owed stays owed. */
export function behindHidden(speech: BehindSpeech): BehindSpeech {
  return { ...speech, text: "" };
}

/** `caughtUp`: `behind` went from a `Ready` status with the item on screen. */
export function behindEnded(speech: BehindSpeech, caughtUp: boolean): BehindSpeech {
  return { text: speech.spoken && caughtUp ? CAUGHT_UP_SPOKEN : "", spoken: false, spokenAt: speech.spokenAt };
}
