// What the index says is wrong with the open note (contracts/ipc.rs `note_warnings`; type-warnings.md "When it
// changes and disappears"; #370; FR-STR-01, FR-STR-02, NFR-PRF-02). Asked when a note is shown, when the index
// becomes ready and on every `index://changed`, one request in flight, and never from the typing path: what a
// keystroke can change here (that the buffer is no longer what was saved) is looked at after the next paint.

import { onBeforeUnmount, ref, shallowRef, watch } from "vue";

import { noteWarnings, onIndexChanged, typeRegistry } from "@/ipc/client";
import type { IndexState } from "@/ipc/generated/IndexState";
import type { NoteWarnings } from "@/ipc/generated/NoteWarnings";
import type { TypeRegistry } from "@/ipc/generated/TypeRegistry";

export const defaultWarningsIpc = { noteWarnings, typeRegistry, onIndexChanged };
export type WarningsIpc = typeof defaultWarningsIpc;

/** What the last word on the note was, for the command that asks when the bar shows nothing. */
export type Checked = "checked" | "undeclared" | "updating" | "type_note" | "unread" | "not_ready" | "unasked";

export interface WarningsSource {
  path: () => string | null;
  vaultId: () => string | null;
  indexKind: () => IndexState["kind"] | null;
  /** The buffer has unsaved edits. */
  dirty: () => boolean;
  /** The disk version the buffer stands on. */
  baseHash: () => string | null;
  /** Changes when `baseHash` may have, other than through `dirty`. */
  baseMoved: () => string | null;
}

/** After the frame that is being made, so that nothing here delays it. */
const afterPaint = (run: () => void): void => {
  requestAnimationFrame(() => setTimeout(run, 0));
};

/** `after`: nothing is asked before it settles. The app gives the first paint mark: the bar is not needed in the
 * first frame, and no question of its own stands before it (NFR-PRF-01). */
export function useNoteWarnings(source: WarningsSource, ipc: WarningsIpc = defaultWarningsIpc, after: Promise<unknown> | null = null) {
  const answer = shallowRef<NoteWarnings | null>(null);
  const types = shallowRef<TypeRegistry | null>(null);
  /** The note `answer` is about. */
  const answerPath = ref<string | null>(null);
  const checked = ref<Checked>("unasked");
  const updating = ref(false);
  const failed = ref(false);
  /** The answer is not about what is in the buffer. */
  const stale = ref(false);

  let generation = 0;
  let asking = false;
  /** One for each call of `refresh` that no request has answered yet. */
  let waiting: (() => void)[] = [];
  let disposed = false;
  let off: (() => void) | null = null;

  function clear(last: Checked): void {
    answer.value = null;
    answerPath.value = null;
    updating.value = false;
    failed.value = false;
    checked.value = last;
  }

  function judge(): void {
    stale.value = answer.value !== null && (failed.value || source.dirty() || answer.value.indexed_hash !== source.baseHash());
  }

  /** Resolves when a request made at or after this call has been answered. One request is in flight at a time, and
   * calls that wait for it share the next one. */
  function refresh(): Promise<void> {
    const answered = new Promise<void>((done) => waiting.push(done));
    void pump();
    return answered;
  }

  async function pump(): Promise<void> {
    if (asking) return;
    asking = true;
    await listening;
    while (waiting.length > 0) {
      const served = waiting.splice(0);
      await ask();
      served.forEach((done) => done());
    }
    asking = false;
  }

  async function ask(): Promise<void> {
    const path = source.path();
    if (path === null || disposed) return;
    const mine = generation;
    try {
      const read = await ipc.noteWarnings({ path });
      let registry = types.value;
      if (mine === generation && read.kind === "ready" && read.value?.warnings.some((w) => w.kind === "not_in_values")) {
        const asked = await ipc.typeRegistry().catch(() => null);
        registry = asked?.kind === "ready" ? asked.value : null;
      }
      if (mine !== generation || disposed) return;
      if (read.kind !== "ready") clear("not_ready");
      else if (read.value === null) clear("unread");
      else if (read.value.check.kind === "updating") {
        // The last rows stay, if there are any.
        checked.value = "updating";
        updating.value = true;
        failed.value = false;
      } else {
        types.value = registry;
        answer.value = read.value;
        answerPath.value = path;
        checked.value = read.value.check.kind;
        updating.value = false;
        failed.value = false;
      }
      judge();
    } catch {
      if (mine === generation) {
        failed.value = true;
        judge();
      }
    }
  }

  // Registered after `after` too (one `listen` fewer before the first paint), and before the first question, so
  // that no change can fall between them: what changed before is in the first answer.
  async function listen(): Promise<void> {
    if (after) await after.catch(() => undefined);
    if (disposed) return;
    const stopListening = await ipc.onIndexChanged((changed) => {
      if (changed.vault_id === source.vaultId()) void refresh();
    });
    if (disposed) stopListening();
    else off = stopListening;
  }
  const listening = listen().catch(() => undefined);

  // Another note, or another vault: what was shown is not about it, and a late answer is dropped.
  watch(
    () => [source.vaultId(), source.path()],
    () => {
      generation += 1;
      clear("unasked");
      judge();
      void refresh();
    },
    { immediate: true },
  );
  watch(
    () => source.indexKind(),
    (kind) => {
      if (kind === "ready") {
        // What was said of the index no longer holds; the note is yet to be asked about.
        if (checked.value === "not_ready") checked.value = "unasked";
        void refresh();
      } else if (kind !== null) {
        generation += 1;
        clear("not_ready");
        judge();
      }
    },
  );
  watch(
    () => [source.dirty(), source.baseMoved()],
    () => {
      if (answer.value !== null) afterPaint(judge);
    },
  );

  onBeforeUnmount(() => {
    disposed = true;
    off?.();
  });

  return { answer, types, answerPath, checked, updating, failed, stale, refresh };
}
