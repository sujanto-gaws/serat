// What the address of a picture written `![alt](address)` allows, and the words of the mark that stands where no
// picture is drawn (task #459; FR-EDT-02, FR-EDT-10, NFR-SEC-01, NFR-USE-02; architecture.md §9.3 and editor.md,
// "Pictures"). Pure, and read from the address alone: nothing here asks or fetches.

import { escapeUntrusted } from "@/refused/refusedText";

/** `web` and `other` are outside the vault: marked at once, never looked up. Not `readAddress`, which takes
 * `logo@2x.png` for a mail address and `www.x.png` for a web one. */
export const pictureAddress = (address: string): "web" | "other" | "vault" =>
  /^(?:\/\/|https?:)/i.test(address) ? "web" : /^[a-z][a-z0-9+.-]*:/i.test(address) ? "other" : "vault";

const MAX_ADDRESS_BYTES = 4096;

/** An address of the vault that can name a file: not empty, and at most 4,096 bytes. Only such a one is sent. */
export function canName(address: string): boolean {
  if (address === "" || address.length > MAX_ADDRESS_BYTES) return false;
  // A UTF-16 unit is at most three bytes of UTF-8, so a short one needs no counting.
  return address.length * 3 <= MAX_ADDRESS_BYTES || new TextEncoder().encode(address).length <= MAX_ADDRESS_BYTES;
}

const SHOWN_MAX = 120;

/** What a mark shows: the alt text, or else the address as written; cut, and escaped as untrusted text. */
export function markText(alt: string, address: string): string {
  // Twice the limit in UTF-16 units holds the limit in characters: a long `data:` address is not spread whole.
  const text = (alt || address).slice(0, SHOWN_MAX * 2);
  return escapeUntrusted([...text].slice(0, SHOWN_MAX).join(""));
}

const OUTSIDE = { web: "web image, never downloaded", other: "image not shown, not a file of this vault" } as const;

export const outsideMarkText = (kind: "web" | "other", shown: string): string => `[${OUTSIDE[kind]}: ${shown}]`;

/** The `alt` of a picture whose author wrote none: the name of the file that was found. Never empty. */
export const fileName = (path: string): string => path.slice(path.lastIndexOf("/") + 1);
