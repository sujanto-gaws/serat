// What a written address is, and the one string that is handed to the system (task #440; FR-EDT-02, NFR-SEC-01;
// threat T-09; architecture.md §9.3). Only `http`, `https` and `mailto` ever leave the app, and what is shown is
// made from what is handed over, the parsed `URL.href`. In a web address a look-alike domain reads as `xn--...`
// there already. A mail address's hint is decoded for reading, so it puts the `xn--...` form beside a domain
// that is not ASCII. Pure; nothing here opens or fetches.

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
const EMAIL = /^[^\s@/:?#<>]+@([^\s@/:?#<>]+)$/;
/** An address written bare: its domain has a dot inside it. Two steps, as one pattern took the square of the
 * domain's length, each time a table was drawn (#448; NFR-PRF-02). */
const isEmail = (text: string): boolean => EMAIL.exec(text)?.[1]!.slice(1, -1).includes(".") ?? false;

export function readAddress(written: string): Address {
  if (CONTROL.test(written)) return { kind: "bad" };
  let text = written.trim();
  if (text.startsWith("<") && text.endsWith(">")) text = text.slice(1, -1).trim();
  // Bare addresses the Markdown reading makes into links without a scheme.
  if (/^www\./i.test(text)) text = `http://${text}`;
  else if (isEmail(text)) text = `mailto:${text}`;
  const scheme = SCHEME.exec(text)?.[1].toLowerCase();
  if (scheme === undefined) return { kind: "path" };
  if (scheme !== "http" && scheme !== "https" && scheme !== "mailto") return { kind: "scheme" };
  if (scheme !== "mailto" && !/^https?:\/\//i.test(text)) return { kind: "bad" };
  try {
    const { href } = new URL(text);
    if (scheme !== "mailto") return { kind: "web", href };
    const rebuilt = mailHref(href);
    return rebuilt === null ? { kind: "bad" } : { kind: "web", href: rebuilt };
  } catch {
    return { kind: "bad" };
  }
}

/** The headers a mail link may set (architecture.md §9.3, "What a mail link may carry"); recipients first. */
const RECIPIENTS = ["to", "cc", "bcc"];
const HEADERS = [...RECIPIENTS, "subject", "body"];
/** As `CONTROL`, but a text may hold line breaks and tabs. */
const BODY_CONTROL = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/;

function decoded(part: string): string | null {
  try {
    return decodeURIComponent(part);
  } catch {
    return null;
  }
}

/** Percent-encodes, with the five marks `encodeURIComponent` leaves alone. */
const encoded = (text: string): string =>
  encodeURIComponent(text).replace(/['()*!]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
/** An address list keeps the marks that make it one readable. */
const encodedRecipients = (text: string): string => encoded(text).replace(/%40/g, "@").replace(/%2B/g, "+").replace(/%2C/g, ",");

/**
 * A mail address built anew from what may be kept of `href`: the recipients in the path and the `HEADERS`.
 * Some mail programs attach the file that `attach=` names, so nothing else gets through, and no fragment. Null
 * where a decoded control character could begin a header of its own. Not `URLSearchParams`, which turns the
 * `+` of `me+list@b.c` into a space.
 */
function mailHref(href: string): string | null {
  const rest = href.slice("mailto:".length).split("#", 1)[0];
  const mark = rest.indexOf("?");
  const path: string[] = [];
  for (const part of (mark < 0 ? rest : rest.slice(0, mark)).split(",")) {
    const address = decoded(part);
    if (address === null) continue;
    if (CONTROL.test(address)) return null;
    path.push(encodedRecipients(address));
  }
  const recipients: string[] = [];
  const others: string[] = [];
  for (const part of mark < 0 ? [] : rest.slice(mark + 1).split("&")) {
    const eq = part.indexOf("=");
    const name = decoded(eq < 0 ? part : part.slice(0, eq))?.toLowerCase();
    const value = decoded(eq < 0 ? "" : part.slice(eq + 1));
    if (name === undefined || value === null) continue;
    if (CONTROL.test(name) || (name === "body" ? BODY_CONTROL : CONTROL).test(value)) return null;
    if (!HEADERS.includes(name)) continue;
    if (RECIPIENTS.includes(name)) recipients.push(`${name}=${encodedRecipients(value)}`);
    else others.push(`${name}=${encoded(value)}`);
  }
  const query = [...recipients, ...others].join("&");
  return `mailto:${path.join(",")}${query === "" ? "" : `?${query}`}`;
}

const SHOWN_MAX = 100;

/** `href` as shown: escaped as untrusted text, a long one cut in the middle so that the scheme and the host
 * stay. A mail address is shown otherwise: `mailHint`. */
export function shownAddress(href: string): string {
  if (href.length <= SHOWN_MAX) return escapeUntrusted(href);
  const origin = /^[a-z]+:\/\/[^/?#]*\/?/i.exec(href)?.[0].length ?? 0;
  const head = Math.max(origin, SHOWN_MAX - 30);
  const tail = Math.max(head, href.length - 25);
  return `${escapeUntrusted(href.slice(0, head))}\u2026${escapeUntrusted(href.slice(tail))}`;
}

/** How much of a subject or a message a mail link's hint shows. */
const TEXT_MAX = 60;

/** `u`: a character outside the BMP is one match, not two halves that cannot be encoded. */
const NOT_ASCII = /[^\x00-\x7f]/gu;
/** Spaces of every width, and the letters that draw as one. */
const BLANKS = /[\s\u115F\u1160\u2800\u3164\uFFA0]+/g;

/** The `xn--` form of a domain that is not ASCII, or null where there is none to show. */
function asciiDomain(domain: string): string | null {
  if (/[/\\?#:%]/.test(domain)) return null; // `URL` would read only part of it
  try {
    const { hostname } = new URL(`http://${domain}`);
    // Mapped to a plain name (full-width or invisible characters), it would pass for the real one.
    return /(^|\.)xn--/.test(hostname) ? hostname : null;
  } catch {
    return null;
  }
}

/** One recipient as the hint shows it: blanks run together, so that nothing is pushed out of sight, and no
 * domain that is not ASCII reads as if it were: `a@pаypal.com (xn--pypal-4ve.com)`. */
function shownRecipient(address: string): string {
  const beside: string[] = [];
  const shown = address.replace(BLANKS, " ").trim().replace(/@([^@\s<>()",;]+)/g, (all, domain: string) => {
    if (domain.search(NOT_ASCII) < 0) return all;
    const ascii = asciiDomain(domain);
    if (ascii === null) return `@${domain.replace(NOT_ASCII, (c) => encodeURIComponent(c))}`;
    beside.push(ascii);
    return all;
  });
  return escapeUntrusted(shown) + beside.map((ascii) => ` (${ascii})`).join("");
}

/** The lines of a mail link's hint, and how many it writes to (editor.md, "A mail link's hint"), read from the
 * address as `mailHref` built it, never from the note's text. Recipients are never cut. */
function mailHint(href: string): { lines: string[]; count: number } {
  const [path, query = ""] = href.slice("mailto:".length).split("?", 2);
  const headers = query === "" ? [] : query.split("&").map((part) => part.split("=", 2) as [string, string]);
  const listed = (name: string, first = ""): string[] =>
    [first, ...headers.filter(([n]) => n === name).map(([, v]) => v)]
      // Each `,` or `;` begins another one, so that the number is never too small.
      .flatMap((value) => decodeURIComponent(value).split(/[,;]/))
      .map(shownRecipient)
      .filter((address) => address !== "");
  const to = listed("to", path);
  const cc = listed("cc");
  const bcc = listed("bcc");
  const lines = [`To: ${to.join(", ") || "none set"}`];
  if (cc.length) lines.push(`Cc: ${cc.join(", ")}`);
  if (bcc.length) lines.push(`Bcc: ${bcc.join(", ")}`);
  for (const [name, label] of [["subject", "Subject"], ["body", "Message"]] as const) {
    for (const [n, value] of headers) {
      if (n !== name) continue;
      const text = [...decodeURIComponent(value).replace(/\r\n|[\r\n\t]/g, " ")];
      const shown = escapeUntrusted(text.slice(0, TEXT_MAX).join(""));
      lines.push(`${label}: ${shown}${text.length > TEXT_MAX ? "\u2026" : ""}`);
    }
  }
  return { lines, count: to.length + cc.length + bcc.length };
}

const toCount = (count: number): string => (count > 1 ? `, to ${count} recipients` : "");

/** The tooltip of a web or email address. */
export function addressTooltip(href: string): string {
  if (!href.startsWith("mailto:")) return `Opens in your browser: ${shownAddress(href)}`;
  const { lines, count } = mailHint(href);
  return [`Opens in your mail app${toCount(count)}`, ...lines].join("\n");
}

/** The strip's line for a web or email link that has the keyboard: one line cannot hold the addresses whole. */
export function focusedLine(href: string): string {
  return href.startsWith("mailto:") ? `opens your mail app${toCount(mailHint(href).count)}` : `opens ${shownAddress(href)}`;
}
