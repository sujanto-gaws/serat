// Words for the notes Serat could not read (docs/03-design/ui/screens/unread-notes.md; #402, US-05, FR-NAV-01).

import type { UnreadReason } from "@/ipc/generated/UnreadReason";
import { REFUSED_NAMES_CAP, refusedCountText } from "@/refused/refusedText";

const notes = (n: number): string => (n === 1 ? "1 note" : `${n} notes`);

/** The strip's words for names not shown, notes not read, or both; `null` = no button. An absent count adds
 * nothing. The two are never added. `spoken` says "1000 or more" where the visible text has "1000+". */
export function leftOutText(names: number | null, unread: number | null): { visible: string; spoken: string } | null {
  const hasNames = names !== null && names > 0;
  const hasNotes = unread !== null && unread > 0;
  if (!hasNames && !hasNotes) return null;
  const capped = hasNames && names >= REFUSED_NAMES_CAP;
  const said = (cap: string): string => {
    if (!hasNotes) return capped ? `${cap} names not shown` : refusedCountText(names)!;
    if (!hasNames) return `${notes(unread)} not read`;
    const count = capped ? `${cap} names` : names === 1 ? "1 name" : `${names} names`;
    return `${count}, ${notes(unread)} left out`;
  };
  return { visible: said(`${REFUSED_NAMES_CAP}+`), spoken: said(`${REFUSED_NAMES_CAP} or more`) };
}

/** Why none is counted: while the index is `Unavailable` it will not be by waiting. The palette adds no period. */
export const notCounted = (searchOff: boolean): string =>
  searchOff ? "Notes are not counted while search is off" : "Notes are not counted yet";
export const NOTHING_LEFT = "Nothing to show here.";

/** A first load that failed, or a later one with the rows of the last good load still up. */
export const unreadFailure = (rows: boolean): string =>
  rows ? "Couldn't refresh the list. It may be out of date." : "Couldn't load the list.";

export function unreadSentence(n: number): string {
  return n === 1
    ? "Serat could not read the text in this note. Search, backlinks and queries may miss it. It is in the file tree. Reading it changed nothing."
    : `Serat could not read the text in ${n} notes. Search, backlinks and queries may miss them. They are in the file tree. Reading them changed nothing.`;
}

const REASONS: Record<UnreadReason, { words: string; open: boolean }> = {
  parser_failed: { words: "Serat failed to read it. This is a fault in Serat, not in your note.", open: true },
  not_utf8: { words: "It is not UTF-8 text, so Serat cannot open it either. Save it as UTF-8 in another app.", open: false },
  not_readable: {
    words:
      "The disk did not let Serat read it. It may open now. It can stay listed until the file changes or the vault is opened again.",
    open: true,
  },
};

/** The row's words, and whether it has `Open`. A value this build does not know gets the fallback. */
export function unreadReason(reason: string): { words: string; open: boolean } {
  return Object.hasOwn(REASONS, reason) ? REASONS[reason as UnreadReason] : { words: "Serat could not read it.", open: true };
}
