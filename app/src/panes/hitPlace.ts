// Where a search hit is, for hits inside a binary (FR-NAV-08, FR-BIN-06; architecture.md §4.5
// "Ruling (task #363)"). The words for a locator, and what the host needs to open one.
// Sheet names, ranges and heading paths come from untrusted files (T-09): callers render the
// result as a text node, each untrusted piece in a `<bdi>`; overrides and controls are made visible here.

import type { HitLocation } from "@/ipc/generated/HitLocation";
import type { Locator } from "@/ipc/generated/Locator";
import type { SearchHit } from "@/ipc/generated/SearchHit";
import { escapeProse } from "@/refused/refusedText";

/** Longest untrusted string shown, so a hostile one cannot swamp the row or its accessible name. */
const UNTRUSTED_CAP = 120;

export interface HitPlace {
  locator: Locator | null;
  heading_path: string | null;
  /** `SearchHit::mime`: it decides what a `section` is called. */
  mime: string | null;
}

/** A hit that opens an asset: always in the viewer pane, never in the text editor (FR-BIN-19). */
export interface AssetHit {
  /** `null` for a property-only hit, which names no place. */
  place: HitPlace | null;
  /** The file changed since it was indexed, so the place may be out (the only check a binary gets). */
  approximate: boolean;
}

export const APPROXIMATE_FILE = "approximate \u2014 this file may have changed since it was indexed";

function untrusted(text: string): string {
  const chars = Array.from(text);
  return escapeProse(chars.length > UNTRUSTED_CAP ? `${chars.slice(0, UNTRUSTED_CAP).join("")}\u2026` : text);
}

const DOCX = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

/** The contract's one `section` means three things (contracts/ipc.rs `Locator::Section`; ADR-0024 Amendment 8). */
function sectionText(section: number, mime: string | null): string {
  if (mime === DOCX) return section === 0 ? "Before the first heading" : `Section ${section}`;
  if (mime === "message/rfc822" && section === 1) return "Message";
  return `Part ${section}`;
}

/** A run of the place line. `isolate` marks text from the file, to be rendered in its own `<bdi>`. */
export interface PlacePart {
  text: string;
  isolate: boolean;
}

const ours = (text: string): PlacePart => ({ text, isolate: false });
const theirs = (text: string): PlacePart => ({ text: untrusted(text), isolate: true });

function locatorParts(locator: Locator | null, mime: string | null): PlacePart[] {
  switch (locator?.kind) {
    case "page":
      return [ours(`Page ${locator.page}`)];
    case "slide":
      return [ours(`Slide ${locator.slide}`)];
    case "section":
      return [ours(sectionText(locator.section, mime))];
    case "cells":
      return locator.sheet === null
        ? [ours("Cells "), theirs(locator.range)]
        : [ours("Sheet \u201C"), theirs(locator.sheet), ours("\u201D, cells "), theirs(locator.range)];
    default:
      return [ours("Place in the file not known")];
  }
}

export function placeParts(place: HitPlace): PlacePart[] {
  const at = locatorParts(place.locator, place.mime);
  return place.heading_path ? [...at, ours(" \u00B7 "), theirs(place.heading_path)] : at;
}

/** The place as one string, for accessible names. */
export function placeText(place: HitPlace): string {
  return placeParts(place)
    .map((part) => part.text)
    .join("");
}

/** The page a PDF should show for this hit, or `null` to leave it where it is. */
export function hitPage(hit: AssetHit | null | undefined): number | null {
  if (!hit?.place) return null;
  const { locator } = hit.place;
  // An unreadable locator opens at the start (contracts/ipc.rs, `ExtractedLocation::locator`).
  if (locator === null) return 1;
  return locator.kind === "page" ? Math.max(1, locator.page) : null;
}

/**
 * The block the editor opens at. An asset's row is a note's block only through a sidecar: without
 * one, there is no note to open, and the asset itself must not reach the editor.
 */
export function blockOf(hit: SearchHit): (HitLocation & { kind: "note" }) | null {
  const at = hit.location;
  return at?.kind === "note" && (hit.kind !== "asset" || hit.sidecar_path !== null) ? at : null;
}

/**
 * Whether the row and the status strip must call the place approximate. In a binary the stat is the
 * only check, so one that was not made (`changed_since_indexed` null or absent) cannot vouch for the
 * place. A note is checked again by hash when it opens.
 */
export function mayHaveChanged(hit: SearchHit): boolean {
  return hit.location?.kind === "asset" ? hit.changed_since_indexed !== false : hit.changed_since_indexed === true;
}

/** What the host opens for an asset: `null` for a note, including a sidecar opened at its block. */
export function assetHitOf(hit: SearchHit): AssetHit | null {
  const at = hit.location;
  if (blockOf(hit) || (at === null && hit.kind !== "asset")) return null;
  return {
    place: at?.kind === "asset" ? { locator: at.locator, heading_path: at.heading_path, mime: hit.mime ?? null } : null,
    approximate: mayHaveChanged(hit),
  };
}
