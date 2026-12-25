// The chunked draw of a large query result (task #309; NFR-PRF-02, FR-STR-10, US-13, goal 2). The rows are
// appended a few at a time, each chunk after a frame has painted, so a key never waits for the whole draw.

/** One row: built and appended to its place. Run in order. */
export type DrawStep = () => void;

/** The time one chunk may take, layout included: about a third of a 60 Hz frame. */
export const CHUNK_MS = 5;
/** Rows appended between two looks at the clock. */
export const CHUNK_BATCH = 5;

/** Runs `steps` in frame-budgeted chunks, the first one only after the next paint. `laidOut` is read after
 * each batch, so that layout counts towards the chunk's budget. `progress` is told the rows drawn after each
 * chunk; `finished` runs in a chunk of its own. Returns the cancel function. */
export function drawInChunks(steps: DrawStep[], laidOut: HTMLElement, progress: (done: number) => void, finished: () => void): () => void {
  let next = 0;
  let frame = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const work = (): void => {
    if (next === steps.length) return finished();
    const start = performance.now();
    let now = start;
    let batch = 0;
    // Another batch only if one as long as the last still fits.
    do {
      const end = Math.min(next + CHUNK_BATCH, steps.length);
      while (next < end) steps[next++]();
      void laidOut.offsetHeight;
      const after = performance.now();
      batch = after - now;
      now = after;
    } while (next < steps.length && now - start + batch <= CHUNK_MS);
    progress(next);
    schedule();
  };
  // A frame callback runs before its paint: the work goes in the task after it.
  const schedule = (): void => {
    frame = requestAnimationFrame(() => {
      timer = setTimeout(work, 0);
    });
  };
  schedule();
  return () => {
    cancelAnimationFrame(frame);
    clearTimeout(timer);
  };
}
