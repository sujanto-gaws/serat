// Where a search hit is, for hits inside a binary (FR-NAV-08, FR-BIN-06; architecture.md §4.5
// "Ruling (task #363)"). The words for a locator, and what the host needs to open one.
// Sheet names, ranges and heading paths come from untrusted files (T-09): callers render the
// result as a text node, and control and bidi characters are made visible here.

import type { Locator } from "@/ipc/generated/Locator";
import type { SearchHit } from "@/ipc/generated/SearchHit";
import { escapeUntrusted } from "@/refused/refusedText";

/** Longest untrusted string shown, so a hostile one cannot swamp the row or its accessible name. */
const UNTRUSTED_CAP = 120;

export interface HitPlace {
  locator: Locator | null;
  heading_path: string | null;
}

/** A hit that opens an asset: always in the viewer pane, never in the text editor (FR-BIN-19). */
export interface AssetHit {
  /** `null` for a property-only hit, which names no place. */
  place: HitPlace | null;
  /** The file changed since it was indexed, so the place may be out (the only check a binary gets). */
  approximate: boolean;
}

export const APPROXIMATE_FILE = "approximate \u2014 this file has changed since it was indexed";

function untrusted(text: string): string {
  const chars = Array.from(text);
  return escapeUntrusted(chars.length > UNTRUSTED_CAP ? `${chars.slice(0, UNTRUSTED_CAP).join("")}\u2026` : text);
}

function locatorText(locator: Locator | null): string {
  switch (locator?.kind) {
    case "page":
      return `Page ${locator.page}`;
    case "slide":
      return `Slide ${locator.slide}`;
    case "section":
      return `Section ${locator.section}`;
    case "cells":
      return locator.sheet === null
        ? `Cells ${untrusted(locator.range)}`
        : `Sheet \u201C${untrusted(locator.sheet)}\u201D, cells ${untrusted(locator.range)}`;
    default:
      return "Place in the file not known";
  }
}

export function placeText(place: HitPlace): string {
  const at = locatorText(place.locator);
  return place.heading_path ? `${at} \u00B7 ${untrusted(place.heading_path)}` : at;
}

/** The page a PDF should show for this hit, or `null` to leave it where it is. */
export function hitPage(hit: AssetHit | null | undefined): number | null {
  if (!hit?.place) return null;
  const { locator } = hit.place;
  // An unreadable locator opens at the start (contracts/ipc.rs, `ExtractedLocation::locator`).
  if (locator === null) return 1;
  return locator.kind === "page" ? Math.max(1, locator.page) : null;
}

/** What the host opens for an asset: `null` for a note, including a sidecar opened at its block. */
export function assetHitOf(hit: SearchHit): AssetHit | null {
  const at = hit.location;
  if (at?.kind === "note" || (at === null && hit.kind !== "asset")) return null;
  return {
    place: at ? { locator: at.locator, heading_path: at.heading_path } : null,
    approximate: hit.changed_since_indexed === true,
  };
}
