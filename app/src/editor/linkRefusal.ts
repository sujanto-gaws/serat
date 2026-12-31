// The words for a link that is not written (ui/screens/editor.md, *A link that cannot be written*; #436).

import type { Refusal } from "@/editor/linkText";
import { escapeUntrusted } from "@/refused/refusedText";

const CUT = 40;

/** A file's or heading's text as a line shows it: cut and escaped. */
function shown(text: string): string {
  const points = Array.from(text);
  return escapeUntrusted(points.length > CUT ? `${points.slice(0, CUT).join("")}\u2026` : text);
}

const quoted = (text: string): string => `\u201C${shown(text)}\u201D`;

/** The reason as a completion entry's second line gives it. */
export function listReason(refused: Refusal): string {
  return refused.cause === "capitals" ? `only capitals differ from ${shown(refused.other!)}` : refused.reason;
}

const NEXT = {
  name: "Rename it outside Serat to link to it.",
  folder: "Rename the folder outside Serat to link to it.",
  heading: "Change the heading to link to it.",
};

/** The status strip's line. `name` is the file's name, or the heading's text. */
export function refusalLine(refused: Refusal, name: string): string {
  switch (refused.cause) {
    case "capitals":
      return `${quoted(refused.self ?? name)} cannot be linked: only capitals differ from ${quoted(refused.other!)}. Rename one of them outside Serat to link to it.`;
    case "elsewhere":
      return `${quoted(name)} was not linked: the link would lead to ${quoted(refused.other!)}. Try again.`;
    case "unchecked":
      return `${quoted(name)} was not linked: ${refused.reason}. Try again.`;
    default:
      return `${quoted(name)} cannot be linked: ${refused.reason}. ${NEXT[refused.cause]}`;
  }
}

/** The line when the note was changed from outside while the index was asked. */
export function changedLine(name: string): string {
  return `${quoted(name)} was not linked: the note changed meanwhile. Choose it again.`;
}
