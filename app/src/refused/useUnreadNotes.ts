// The open panel's page of notes Serat could not read (unread-notes.md, "The panel"; #402, #404, US-05).
// It is asked again when the count changes and on every `index://changed`, since one note can be fixed as
// another breaks. Events are coalesced: at most one request waits, and a steady stream cannot put it off.

import { onBeforeUnmount, onMounted, ref, watch, type Ref } from "vue";

import type { IndexRead } from "@/ipc/generated/IndexRead";
import type { UnreadNotesList } from "@/ipc/generated/UnreadNotesList";
import type { UnreadNotesListArgs } from "@/ipc/generated/UnreadNotesListArgs";
import { REFETCH_DEBOUNCE_MS } from "@/refused/refusedText";

/** `UNREAD_NOTES_LIST_MAX` in contracts/ipc.rs: one page. */
export const UNREAD_PAGE = 500;

export function useUnreadNotes(options: {
  open: Ref<boolean>;
  /** `IndexStatus.unread_notes`; `null` = not counted. */
  count: () => number | null;
  load: (args: UnreadNotesListArgs) => Promise<IndexRead<UnreadNotesList>>;
  onIndexChanged: (handler: () => void) => Promise<() => void>;
  /** Makes a change to what the panel shows, keeping focus inside it. */
  settle: (update: () => void) => Promise<void>;
}) {
  const page = ref<UnreadNotesList | null>(null);
  const offset = ref(0);
  const failed = ref(false);
  const notReady = ref(false);
  /** Rows have been shown since the panel was opened. */
  const shown = ref(false);
  let seq = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let unlisten: (() => void) | null = null;
  let disposed = false;

  /** Nothing to ask while the count is absent, or zero with no rows to take away. */
  const wanted = (): boolean => {
    const n = options.count();
    return options.open.value && n !== null && (n > 0 || page.value !== null);
  };

  function drop(): void {
    seq += 1;
    if (timer) clearTimeout(timer);
    timer = null;
  }

  async function fetchPage(at: number): Promise<void> {
    const mine = ++seq;
    try {
      let read = await options.load({ offset: at, limit: UNREAD_PAGE });
      // The list shrank under this page: show the last page that exists.
      if (read.kind === "ready" && at > 0 && read.value.entries.length === 0) {
        at = Math.max(0, Math.floor((read.value.total - 1) / UNREAD_PAGE) * UNREAD_PAGE);
        if (mine !== seq) return;
        read = await options.load({ offset: at, limit: UNREAD_PAGE });
      }
      if (mine !== seq) return;
      const answer = read;
      await options.settle(() => {
        failed.value = false;
        notReady.value = answer.kind === "not_ready";
        page.value = answer.kind === "ready" ? answer.value : null;
        offset.value = at;
        if (page.value && page.value.total > 0) shown.value = true;
      });
    } catch {
      if (mine !== seq) return;
      await options.settle(() => (failed.value = true)); // no retry loop: Retry asks again
    }
  }

  function schedule(): void {
    if (timer || !wanted()) return;
    timer = setTimeout(() => {
      timer = null;
      if (wanted()) void fetchPage(offset.value);
    }, REFETCH_DEBOUNCE_MS);
  }

  /** The panel is opening. */
  function start(): void {
    drop();
    page.value = null;
    offset.value = 0;
    failed.value = false;
    notReady.value = false;
    shown.value = false;
    if (wanted()) void fetchPage(0);
  }

  watch(options.count, (next, before) => {
    if (!options.open.value) return;
    if (next === null) {
      drop();
      void options.settle(() => {
        page.value = null;
        failed.value = false;
        notReady.value = false;
      });
    } else if (before === null && next > 0) void fetchPage(0);
    else schedule();
  });
  onMounted(() => {
    options
      .onIndexChanged(schedule)
      .then((off) => {
        if (disposed) off();
        else unlisten = off;
      })
      .catch(() => undefined);
  });
  onBeforeUnmount(() => {
    disposed = true;
    drop();
    unlisten?.();
  });

  return { page, offset, failed, notReady, shown, start, stop: drop, fetchPage };
}
