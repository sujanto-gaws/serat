// What is spoken of an index that has fallen behind (index-state-copy.md, "Search is behind", *Spoken*; #423;
// NFR-USE-02). Pure, so that the rules are in one place, the four the designer has still to settle included.
// As built until then:
//   1. `behind` ending because of a rebuild or a vault switch: "Search has caught up." is not said, it would
//      be false (`behindEnded`, `caughtUp`).
//   2. The five minutes are not carried over to another vault (`SILENT`, which a new index session takes).
//   3. Spoken under the vault folder's words (#399): nothing of those is built in the front end, so `behind`
//      alone decides.
//   4. Focus when the item goes under those words: as when it clears (App.vue, `SearchBehind`'s
//      `focus-fallback`).

import { BEHIND_SPOKEN, CAUGHT_UP_SPOKEN } from "@/index/indexText";

/** Spoken again only when this long has passed since it last was, so a lock that comes and goes does not
 * talk over the writing. */
export const BEHIND_QUIET_MS = 5 * 60_000;

export interface BehindSpeech {
  /** The live region's text. */
  text: string;
  /** The appearance now standing was spoken, so its end may be too. */
  spoken: boolean;
  /** When an appearance was last spoken. */
  spokenAt: number | null;
}

export const SILENT: Readonly<BehindSpeech> = { text: "", spoken: false, spokenAt: null };

export function behindAppeared(speech: BehindSpeech, now: number): BehindSpeech {
  const speak = speech.spokenAt === null || now - speech.spokenAt >= BEHIND_QUIET_MS;
  return { text: speak ? BEHIND_SPOKEN : "", spoken: speak, spokenAt: speak ? now : speech.spokenAt };
}

/** `caughtUp`: the index is still `Ready` and no longer behind. */
export function behindEnded(speech: BehindSpeech, caughtUp: boolean): BehindSpeech {
  return { text: speech.spoken && caughtUp ? CAUGHT_UP_SPOKEN : "", spoken: false, spokenAt: speech.spokenAt };
}
