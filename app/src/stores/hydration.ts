// Online-only downloads (ADR-0018 Amendment 1; FR-VLT-12, US-43): the one file the user is opening (the
// pane) and the embed placeholders of the open note, sharing one `hydrate` call per path. `download` and
// `downloadEmbed` are called only from a user's explicit open, Download or Retry: never in a loop, never
// from restore, drawing an embed, index change or the list itself.

import { defineStore } from "pinia";
import { markRaw } from "vue";

import { hydrate, hydrateCancel, isIpcError } from "@/ipc/client";
import type { Hydrated } from "@/ipc/generated/Hydrated";
import type { HydrationProgress } from "@/ipc/generated/HydrationProgress";

export type HydrationPhase = "online" | "downloading" | "failed" | "missing" | "error";

export interface OnlineOnlyState {
  path: string;
  phase: HydrationPhase;
  /** Bytes read so far; 0 while the sync client has not returned anything. */
  bytes: number;
  /** The file's size, from the caller or the progress event; `null` when neither has it. */
  total: number | null;
}

/** An embedded file known to be online only. No record: draw the content as usual. */
export interface EmbedDownload {
  /** `gone`: missing or refused for good; the placeholder is the ordinary not-loaded one. */
  phase: "online" | "downloading" | "failed" | "gone";
  bytes: number;
  total: number | null;
}

/** Numbers each `download`, so the answer of a superseded one changes nothing. */
let attempts = 0;

function failurePhase(error: unknown): HydrationPhase {
  const kind = isIpcError(error) ? error.kind : null;
  return kind === "not_local" ? "online" : kind === "io" ? "failed" : kind === "not_found" ? "missing" : "error";
}

export const useHydrationStore = defineStore("hydration", {
  state: () => ({
    pane: null as OnlineOnlyState | null,
    attempt: 0,
    /** By vault path, outside any widget: CodeMirror destroying a placeholder cancels nothing. */
    embeds: {} as Record<string, EmbedDownload>,
    /** The `hydrate` calls pending and not cancelled. */
    inflight: markRaw(new Map<string, Promise<Hydrated>>()),
    /** `asset_info` asked of embeds, by path; cleared when the index changes or the host note goes. */
    asked: markRaw(new Map<string, Promise<void>>()),
    /** An answer carried no `local`: this platform gives no signal (Linux), so nothing more is asked. */
    noSignal: false,
    /** Bumped when the vault closes: an answer asked for before then records nothing. */
    generation: 0,
  }),
  actions: {
    /** Show "Stored online only" with Download. Downloads nothing. */
    offer(path: string, total: number | null = null) {
      if (this.pane?.path !== path) this.close();
      this.attempt = ++attempts;
      this.pane = { path, phase: "online", bytes: 0, total };
    },
    /** The one `hydrate` call of a path, joined if it is already pending. */
    request(path: string): Promise<Hydrated> {
      let call = this.inflight.get(path);
      const record = this.embeds[path];
      if (record) {
        if (!call) record.bytes = 0;
        record.phase = "downloading";
      }
      if (call) return call;
      call = hydrate({ path });
      this.inflight.set(path, call);
      const generation = this.generation;
      // Registered before any awaiter's, so the placeholders are settled when `download` resumes.
      call.then(
        () => {
          if (generation !== this.generation) return;
          if (this.inflight.get(path) === call) this.inflight.delete(path);
          delete this.embeds[path]; // local now: placeholders draw the content again
        },
        (error: unknown) => {
          if (generation !== this.generation) return;
          if (this.inflight.get(path) === call) this.inflight.delete(path);
          else if (this.inflight.has(path)) return; // cancelled and asked again since
          const waiting = this.embeds[path];
          if (!waiting) return;
          const phase = failurePhase(error);
          waiting.phase = phase === "online" || phase === "failed" ? phase : "gone";
          waiting.bytes = 0;
        },
      );
      return call;
    },
    /**
     * One `hydrate` call for one file. Resolves `true` when the file is now local and this is still the
     * pane the user is waiting on. A download of the same path already in flight is not asked for twice
     * (`false`: the first caller opens it). One an embed started is taken over.
     */
    async download(path: string, total: number | null = null): Promise<boolean> {
      if (this.pane?.path === path && this.pane.phase === "downloading") return false;
      const embed = this.embeds[path];
      const known = total ?? (this.pane?.path === path ? this.pane.total : null) ?? embed?.total ?? null;
      if (this.pane?.path !== path) this.close();
      const attempt = (this.attempt = ++attempts);
      const bytes = this.inflight.has(path) ? (embed?.bytes ?? 0) : 0;
      this.pane = { path, phase: "downloading", bytes, total: known };
      try {
        const done = await this.request(path);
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
    /** `asset_info` said an embedded file is online only. Downloads nothing. */
    learn(path: string, total: number | null) {
      if (this.embeds[path]) return;
      this.embeds[path] = { phase: this.inflight.has(path) ? "downloading" : "online", bytes: 0, total };
    },
    /** An embed found local by other means (the sync client): drop an idle record. */
    found(path: string) {
      if (this.embeds[path]?.phase === "online") delete this.embeds[path];
    },
    /** A placeholder's Download or Retry. Opens nothing and moves no focus. */
    downloadEmbed(path: string) {
      const record = this.embeds[path];
      if (!record || record.phase === "downloading" || record.phase === "gone") return;
      void this.request(path).catch(() => undefined); // `request` records the outcome
    },
    /** The file arrived but the ordinary read of it failed: the pane says why, with no raw error. */
    fail(path: string, error: unknown) {
      if (this.pane?.path !== path) return;
      this.pane.phase = failurePhase(error);
      this.pane.bytes = 0;
    },
    /** Best effort (the sync client may carry on). The pending `hydrate`'s answer decides what shows. */
    cancelPath(path: string) {
      if (!this.inflight.delete(path)) return;
      void hydrateCancel({ path }).catch(() => undefined);
    },
    cancel() {
      if (this.pane?.phase === "downloading") this.cancelPath(this.pane.path);
    },
    /** The pane is closed or replaced: a download nobody waits for is cancelled. */
    close() {
      if (this.pane && this.embeds[this.pane.path]?.phase !== "downloading") this.cancel();
      this.reset();
    },
    /** Forget the pane without a command. */
    reset() {
      this.attempt = ++attempts;
      this.pane = null;
    },
    /** The host note is closed or replaced: cancel what only its placeholders were waiting for. */
    releaseEmbeds() {
      const awaited = this.pane?.phase === "downloading" ? this.pane.path : null;
      for (const [path, record] of Object.entries(this.embeds)) {
        if (record.phase === "downloading" && path !== awaited) this.cancelPath(path);
      }
      this.embeds = {};
      this.asked.clear();
    },
    /** The vault closed, which cancels on the Rust side. */
    resetVault() {
      this.generation += 1;
      this.inflight.clear();
      this.asked.clear();
      this.noSignal = false;
      this.embeds = {};
      this.reset();
    },
    progress(event: HydrationProgress) {
      // `done` decides nothing: `hydrate`'s answer does.
      const bytes = event.bytes_so_far;
      if (bytes === undefined || bytes === null) return;
      const total = event.total_bytes;
      const waiting = [this.pane?.path === event.path ? this.pane : null, this.embeds[event.path]];
      for (const record of waiting) {
        if (record?.phase !== "downloading") continue;
        record.bytes = bytes;
        if (total !== undefined) record.total = total;
      }
    },
  },
});
