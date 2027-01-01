// The page's points of a start (task #219, architecture §3.4 "What `S_shell` and `S_settle` are made of"; ADR-0014;
// NFR-PRF-01). `main.ts` imports this first and it imports nothing, so its statement is the first of our code to run.
//
// A point is one reading of the page's clock and one store, taken whether or not a trace is wanted. The values travel
// as optional arguments of `mark_first_paint`; nothing is called for them.

export type StartupPoint = "entryRunMs" | "modulesRunMs" | "mountedMs";

const taken: Partial<Record<StartupPoint, number>> = {};

/** Stores the page's clock for `point`; the first value stays. */
export function takePoint(point: StartupPoint): void {
  taken[point] ??= performance.now();
}

/** The points taken so far; one that was not taken has no key. */
export function takenPoints(): Partial<Record<StartupPoint, number>> {
  return { ...taken };
}

takePoint("entryRunMs");
