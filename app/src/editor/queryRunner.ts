// Runs the statements of the fenced `sq` blocks (task #288; FR-STR-06..09, US-11/US-12). Nothing here
// builds or evaluates a query (C-03): the block's text goes to `query` as written. Nothing runs on the
// editor's update cycle: a run starts from a timer (NFR-PRF-02).
//
// Answers are cached per (note path, block text) with the index generation they were asked at.
// `index://changed` moves the generation; only blocks that are on screen (subscribed) run again, once
// per burst of events, and the others run when they are next shown.

import { isIpcError } from "@/ipc/client";
import type { IpcError } from "@/ipc/client";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import type { QueryIpcAdapter } from "@/ipc/queryAdapter";

/** How long a block's text must have been on screen, or an index change pending, before it is run. */
export const QUERY_SETTLE_MS = 200;
/** Cached blocks nothing shows are dropped beyond this many entries. */
const CACHE_LIMIT = 50;

export interface QueryState {
  /** The last rows received. Kept beside a `types_updating` refusal (ADR-0021 Amendment 1, section 4). */
  answer: QueryAnswer | null;
  /** `"failed"` is any rejection that is not an `IpcError`. */
  error: IpcError | "failed" | null;
}

export type QueryListener = (state: QueryState) => void;

interface Entry {
  text: string;
  path: string | null;
  state: QueryState | null;
  /** The index generation `state` was asked at. */
  generation: number;
  timer: ReturnType<typeof setTimeout> | null;
  inFlight: boolean;
  listeners: Set<QueryListener>;
}

export class QueryRunner {
  private readonly entries = new Map<string, Entry>();
  private generation = 0;
  private readonly watchers = new Set<(text: string) => void>();

  constructor(private readonly ipc: Pick<QueryIpcAdapter, "query">) {}

  /** Watches one block. The listener gets the cached state at once, if any; a missing or stale one is
   * run after `QUERY_SETTLE_MS`. Returns the unsubscribe function. */
  subscribe(text: string, path: string | null, listener: QueryListener): () => void {
    const key = JSON.stringify([path, text]);
    let entry = this.entries.get(key);
    if (!entry) {
      this.prune();
      entry = { text, path, state: null, generation: -1, timer: null, inFlight: false, listeners: new Set() };
      this.entries.set(key, entry);
    }
    const watched = entry;
    watched.listeners.add(listener);
    if (watched.state) listener(watched.state);
    if (watched.generation < this.generation) this.schedule(watched);
    return () => {
      watched.listeners.delete(listener);
      if (watched.listeners.size === 0 && watched.timer !== null) {
        clearTimeout(watched.timer);
        watched.timer = null;
      }
    };
  }

  /** Told the block text of every reply, whether or not the block is on screen. */
  watch(watcher: (text: string) => void): () => void {
    this.watchers.add(watcher);
    return () => this.watchers.delete(watcher);
  }

  /** The cached state of a block, without running it. */
  peek(text: string, path: string | null): QueryState | null {
    return this.entries.get(JSON.stringify([path, text]))?.state ?? null;
  }

  /** `index://changed`. A timer already pending is left alone, so a steady stream of events cannot
   * starve the run. */
  invalidate(): void {
    this.generation++;
    for (const entry of this.entries.values()) {
      if (entry.listeners.size > 0) this.schedule(entry);
    }
  }

  /** The index reached `ready`: blocks refused as unavailable run again, commit or no commit. */
  indexReady(): void {
    for (const entry of this.entries.values()) {
      const error = entry.state?.error;
      if (error && error !== "failed" && error.kind === "index_unavailable") {
        entry.generation = -1;
        if (entry.listeners.size > 0) this.schedule(entry);
      }
    }
  }

  /** Forgets everything (the vault closed). Replies still in flight are dropped. */
  reset(): void {
    for (const entry of this.entries.values()) {
      if (entry.timer !== null) clearTimeout(entry.timer);
    }
    this.entries.clear();
  }

  private prune(): void {
    if (this.entries.size < CACHE_LIMIT) return;
    for (const [key, entry] of this.entries) {
      if (entry.listeners.size === 0 && !entry.inFlight) this.entries.delete(key);
    }
  }

  private schedule(entry: Entry): void {
    if (entry.timer !== null || entry.inFlight) return; // a run in flight checks the generation when it ends
    entry.timer = setTimeout(() => {
      entry.timer = null;
      void this.run(entry);
    }, QUERY_SETTLE_MS);
  }

  private async run(entry: Entry): Promise<void> {
    const key = JSON.stringify([entry.path, entry.text]);
    const asked = this.generation;
    entry.inFlight = true;
    let state: QueryState;
    try {
      state = { answer: await this.ipc.query({ text: entry.text, this_path: entry.path }), error: null };
    } catch (rejected) {
      const error = isIpcError(rejected) ? rejected : "failed";
      const keep = error !== "failed" && error.kind === "types_updating";
      state = { answer: keep ? (entry.state?.answer ?? null) : null, error };
    }
    entry.inFlight = false;
    if (this.entries.get(key) !== entry) return; // reset while it ran
    entry.state = state;
    entry.generation = asked;
    for (const listener of entry.listeners) listener(state);
    for (const watcher of this.watchers) watcher(entry.text);
    if (asked < this.generation && entry.listeners.size > 0) this.schedule(entry);
  }
}
