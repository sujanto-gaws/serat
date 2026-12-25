// The one online-only file the user is opening (ADR-0018 Amendment 1; FR-VLT-12, US-43): what the pane
// shows and the single `hydrate` call behind it. `download` is called only from a user's explicit open,
// Download or Retry: never in a loop, never from restore, embed, index change or the list itself.

import { defineStore } from "pinia";

import { hydrate, hydrateCancel, isIpcError } from "@/ipc/client";
import type { HydrationProgress } from "@/ipc/generated/HydrationProgress";

export type HydrationPhase = "online" | "downloading" | "failed" | "missing" | "error";

export interface OnlineOnlyState {
  path: string;
  phase: HydrationPhase;
  /** Bytes read so far; 0 while the sync client has not returned anything. */
  bytes: number;
  /** The file's size, when the caller knew it (the progress event carries none). */
  total: number | null;
}

/** Numbers each `download`, so the answer of a superseded one changes nothing. */
let attempts = 0;

function failurePhase(error: unknown): HydrationPhase {
  const kind = isIpcError(error) ? error.kind : null;
  return kind === "not_local" ? "online" : kind === "io" ? "failed" : kind === "not_found" ? "missing" : "error";
}

export const useHydrationStore = defineStore("hydration", {
  state: () => ({ pane: null as OnlineOnlyState | null, attempt: 0 }),
  actions: {
    /** Show "Stored online only" with Download. Downloads nothing. */
    offer(path: string, total: number | null = null) {
      if (this.pane?.path !== path) this.close();
      this.attempt = ++attempts;
      this.pane = { path, phase: "online", bytes: 0, total };
    },
    /**
     * One `hydrate` call for one file. Resolves `true` when the file is now local and this is still the
     * pane the user is waiting on. A download of the same path already in flight is not asked for twice
     * (`false`: the first caller opens it).
     */
    async download(path: string, total: number | null = null): Promise<boolean> {
      if (this.pane?.path === path && this.pane.phase === "downloading") return false;
      const known = total ?? (this.pane?.path === path ? this.pane.total : null);
      if (this.pane?.path !== path) this.close();
      const attempt = (this.attempt = ++attempts);
      this.pane = { path, phase: "downloading", bytes: 0, total: known };
      try {
        const done = await hydrate({ path });
        if (attempt !== this.attempt || !this.pane) return false;
        this.pane.total = done.size;
        return true;
      } catch (error) {
        if (attempt !== this.attempt || !this.pane) return false;
        this.pane.phase = failurePhase(error);
        this.pane.bytes = 0;
        return false;
      }
    },
    /** The file arrived but the ordinary read of it failed: the pane says why, with no raw error. */
    fail(path: string, error: unknown) {
      if (this.pane?.path !== path) return;
      this.pane.phase = failurePhase(error);
      this.pane.bytes = 0;
    },
    /** Best effort (the sync client may carry on). The pending `hydrate`'s answer decides what shows. */
    cancel() {
      if (this.pane?.phase !== "downloading") return;
      void hydrateCancel({ path: this.pane.path }).catch(() => undefined);
    },
    /** The pane is closed or replaced: a download nobody waits for is cancelled. */
    close() {
      this.cancel();
      this.reset();
    },
    /** Forget without a command: the vault closed, which cancels on the Rust side. */
    reset() {
      this.attempt = ++attempts;
      this.pane = null;
    },
    progress(event: HydrationProgress) {
      // `done` decides nothing: `hydrate`'s answer does.
      if (this.pane?.phase !== "downloading" || this.pane.path !== event.path) return;
      this.pane.bytes = event.bytes_so_far ?? this.pane.bytes;
    },
  },
});
