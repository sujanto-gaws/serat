// `IndexStatus.behind` (#423; architecture.md §3.1.2), whose type is the contract's, and of
// `IndexStatus.vault_folder` (#399) no more than whether it is there. The contract has no `vault_folder` yet:
// until it does, its shape is known here alone.

import type { BehindCause } from "@/ipc/generated/BehindCause";
import type { IndexStatus } from "@/ipc/generated/IndexStatus";

export type { BehindCause };

export type IndexStatusWithBehind = IndexStatus & { vault_folder?: string | null };

/** Every cause the contract has: a new one, or one gone, fails the type check here. */
const CAUSES: Record<BehindCause, true> = { locked: true, disk_full: true, read_only: true, other: true };

/** `null`: not behind. A cause this front end does not know is shown as `other`. */
export function behindCause(value: string | null | undefined): BehindCause | null {
  if (value === undefined || value === null) return null;
  return Object.hasOwn(CAUSES, value) ? (value as BehindCause) : "other";
}
