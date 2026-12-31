// What a written address is, and the one string that is handed to the system (task #440; FR-EDT-02, NFR-SEC-01;
// threat T-09; architecture.md §9.3). Only `http`, `https` and `mailto` ever leave the app, and what is shown is
// exactly what is handed over: the parsed `URL.href`, so a look-alike domain reads as `xn--...`. Pure; nothing
// here opens or fetches.

import { escapeUntrusted } from "@/refused/refusedText";

export type Address =
  /** A web or email address: `href` is what is shown and handed over. */
  | { kind: "web"; href: string }
  /** Any other scheme. */
  | { kind: "scheme" }
  /** No scheme: a Markdown link to a note or a file (#437). */
  | { kind: "path" }
  /** Cannot be read as an address; nothing opens. */
  | { kind: "bad" };

// `new URL` drops tabs and line ends and trims controls on its own, so they are refused before it.
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;
const SCHEME = /^([a-z][a-z0-9+.-]*):/i;
const EMAIL = /^[^\s@/:?#<>]+@[^\s@/:?#<>]+\.[^\s@/:?#<>]+$/;

export function readAddress(written: string): Address {
  if (CONTROL.test(written)) return { kind: "bad" };
  let text = written.trim();
  if (text.startsWith("<") && text.endsWith(">")) text = text.slice(1, -1).trim();
  // Bare addresses the Markdown reading makes into links without a scheme.
  if (/^www\./i.test(text)) text = `http://${text}`;
  else if (EMAIL.test(text)) text = `mailto:${text}`;
  const scheme = SCHEME.exec(text)?.[1].toLowerCase();
  if (scheme === undefined) return { kind: "path" };
  if (scheme !== "http" && scheme !== "https" && scheme !== "mailto") return { kind: "scheme" };
  if (scheme !== "mailto" && !/^https?:\/\//i.test(text)) return { kind: "bad" };
  try {
    return { kind: "web", href: new URL(text).href };
  } catch {
    return { kind: "bad" };
  }
}

const SHOWN_MAX = 100;

/** `href` as shown: escaped as untrusted text, a long one cut in the middle so that the scheme and the host
 * stay. */
export function shownAddress(href: string): string {
  if (href.length <= SHOWN_MAX) return escapeUntrusted(href);
  const origin = /^(?:[a-z]+:\/\/[^/?#]*\/?|mailto:)/i.exec(href)?.[0].length ?? 0;
  const head = Math.max(origin, SHOWN_MAX - 30);
  const tail = Math.max(head, href.length - 25);
  return `${escapeUntrusted(href.slice(0, head))}\u2026${escapeUntrusted(href.slice(tail))}`;
}

/** The tooltip of a web or email address. */
export function addressTooltip(href: string): string {
  return `Opens in your ${href.startsWith("mailto:") ? "mail app" : "browser"}: ${shownAddress(href)}`;
}
