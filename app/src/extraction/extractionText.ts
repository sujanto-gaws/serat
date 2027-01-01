// Copy for the strip's extraction fact: docs/03-design/ui/index-state-copy.md, "Extraction off or unavailable"
// (#261, #294; FR-BIN-07..10, NFR-USE-03, ADR-0024 Amendment 3). The words are that table's, verbatim.

import type { ExtractionStatus } from "@/ipc/generated/ExtractionStatus";

export interface ExtractionCopy {
  /** Identifies the fact for the announcement and the dismissal: a changed state or reason is a new fact. */
  key: string;
  text: string;
  detail: string;
  /** What could not be applied, as the back end reported it (`off` only). Shown in the panel, read by nothing. */
  reported?: string;
}

const ROWS: Record<string, Omit<ExtractionCopy, "key" | "reported">> = {
  "off,confinement_unavailable": {
    text: "Extraction off: documents cannot be read safely; cached documents stay searchable",
    detail:
      "Serat reads a document only inside a sandbox, and it has none to use here, so it is not reading new documents. Your documents stay listed in Files and are not changed. You can keep editing and searching your notes.",
  },
  "unavailable,workers_missing": {
    text: "Extraction off: the document readers are not installed; cached documents stay searchable",
    detail:
      "The programs that read documents are not beside Serat. Reinstalling Serat restores them. Your notes and files are not changed. You can keep editing.",
  },
  "unavailable,start_failed": {
    text: "Extraction off: it could not start; cached documents stay searchable",
    detail:
      "Serat could not start reading documents. Opening the vault again tries again. Your notes and files are not changed. You can keep editing.",
  },
};

const GENERIC = {
  text: "Extraction off; cached documents stay searchable",
  detail: "Serat is not reading new documents. Your notes and files are not changed. You can keep editing.",
};

/** `null` for `on` and for an absent field: the strip shows nothing. A reason without a row (added to the
 * contract after this build) renders the generic line, never an error (goal 5). */
export function describeExtraction(status: ExtractionStatus | null): ExtractionCopy | null {
  if (status === null || status.state === "on") return null;
  const key = `${status.state},${status.reason}`;
  const reported = status.state === "off" ? status.detail : undefined;
  return { key, ...(Object.hasOwn(ROWS, key) ? ROWS[key] : GENERIC), ...(reported?.trim() ? { reported } : {}) };
}
