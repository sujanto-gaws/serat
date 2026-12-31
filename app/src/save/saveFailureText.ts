// Copy of the not-saved line (docs/03-design/ui/screens/editor.md, "The not-saved line"; FR-EDT-01,
// NFR-REL-01). The words are the spec's, verbatim, reasons included.

import { isIpcError } from "@/ipc/client";
import type { IpcError } from "@/ipc/generated/IpcError";
import { escapeUntrusted } from "@/refused/refusedText";

/** Said once per failure episode. */
export const NOT_SAVED_SAID = "Not saved. The status bar says why.";

/** A loss line around the note's name, which the panel and the strip isolate in a `<bdi>`. */
export const LOST_BEFORE = "last changes lost: ";
export const LOST_AFTER = " was not saved before its vault closed";

/** `name` is the path already escaped by the file-name rule. */
export const lostLine = (name: string): string => `${LOST_BEFORE}${name}${LOST_AFTER}`;

/** Why a save failed, by the error's kind (editor.md, "The reason words"). */
const REASONS: Partial<Record<IpcError["kind"], string>> = {
  io: "the system would not write the file",
  vault_not_found: "no vault is open",
  path_escapes_vault: "this path is not allowed in the vault",
  not_local: "the note is stored online only",
  not_found: "the note is no longer there",
  not_writable: "Serat does not write this kind of file",
  not_utf8: "the file is not UTF-8 text",
  stale_hash: "the file changed on disk",
  invalid_patch: "Serat could not prepare the save",
  malformed_hash: "Serat could not prepare the save",
};

/** Serat's words for a failed save: never the error as data, nor the system's message. */
export function saveErrorReason(error: unknown): string {
  return (isIpcError(error) && REASONS[error.kind]) || "an unexpected error";
}

/** What the system said of an `io` failure, for the panel alone, shown by the file-name rule: it can hold a
 * path. `null` when there is nothing to show. */
export function saveSystemMessage(error: unknown): string | null {
  return isIpcError(error) && error.kind === "io" && error.message ? escapeUntrusted(error.message) : null;
}
