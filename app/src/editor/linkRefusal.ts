// The words for a link that cannot be written (ui/screens/editor.md, *A link that cannot be written*; #436).

import type { Refusal } from "@/editor/linkText";
import { escapeUntrusted } from "@/refused/refusedText";

const CUT = 40;

const NEXT: Record<Refusal["cause"], string> = {
  name: "Rename it outside Serat to link to it.",
  folder: "Rename the folder outside Serat to link to it.",
  heading: "Change the heading to link to it.",
  unconfirmed: "Try again.",
};

/** The status strip's line. `name` is the file's name, or the heading's text. */
export function refusalLine(refused: Refusal, name: string): string {
  const points = Array.from(name);
  const shown = points.length > CUT ? `${points.slice(0, CUT).join("")}\u2026` : name;
  return `\u201C${escapeUntrusted(shown)}\u201D cannot be linked: ${refused.reason}. ${NEXT[refused.cause]}`;
}
