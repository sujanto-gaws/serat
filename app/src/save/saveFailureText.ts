// Copy of the not-saved line (docs/03-design/ui/screens/editor.md, "The not-saved line"; FR-EDT-01,
// NFR-REL-01). The words are the spec's, verbatim, except the reasons per error kind, which it has none of yet.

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

/** Why a save failed, by the kind `save_patch` or `write_file` answered with. */
const REASONS: Partial<Record<IpcError["kind"], string>> = {
  vault_not_found: "the vault folder could not be reached",
  path_escapes_vault: "the note's path leads outside the vault",
  not_local: "the note is stored online only",
  not_found: "the note is no longer there",
  not_writable: "this file cannot be written",
  not_utf8: "the file is not UTF-8 text",
  stale_hash: "the file changed on disk",
  invalid_patch: "Serat could not prepare the save",
  malformed_hash: "Serat could not prepare the save",
};

/** Plain words for a failed save, never the error as data. The system's own message can hold a path, so it
 * is shown by the file-name rule. */
export function saveErrorReason(error: unknown): string {
  if (!isIpcError(error)) return "the save failed";
  if (error.kind === "io") {
    const message = error.message.replace(/ \(os error \d+\)$/, "").trim();
    return message ? escapeUntrusted(message) : "the disk refused the write";
  }
  return REASONS[error.kind] ?? "the save failed";
}
