// `IndexStatus.behind` (#423; architecture.md §3.1.2). The one place the front end knows its shape until the
// generated type has it: then `IndexStatusWithBehind` is `IndexStatus`, one line.

import type { IndexStatus } from "@/ipc/generated/IndexStatus";

export type IndexStatusWithBehind = IndexStatus & { behind?: string | null };

const CAUSES = ["locked", "disk_full", "read_only", "other"] as const;
export type BehindCause = (typeof CAUSES)[number];

/** `null`: not behind. A cause this front end does not know is shown as `other`. */
export function behindCause(value: string | null | undefined): BehindCause | null {
  if (value === undefined || value === null) return null;
  return CAUSES.find((cause) => cause === value) ?? "other";
}
