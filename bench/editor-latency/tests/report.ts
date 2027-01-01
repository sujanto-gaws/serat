// Shared output for the NFR-PRF-02 specs (controls and subject): the rule statement every run
// prints, and the one-line formatting of a RunSummary. Serves NFR-PRF-02.
import type { RunSummary } from "./measure";

export const pct = (x: number) => (x * 100).toFixed(1) + "%";
/** Engine label with the Chromium version (9.3 Basis: every figure carries the version and the measured R). */
export const ENGINE = (version: string | undefined) =>
  process.env.SERAT_WEBVIEW2_HOST
    ? `WebView2 ${version ?? "version unknown"} in the bench host window, not the Serat app (task #480)`
    : `headless Chromium ${version ?? "version unknown"} [${process.env.SERAT_BROWSER ?? "browser unknown"}] (not gate-eligible)`;

export const RULE_STATEMENT = (version: string | undefined) =>
  `engine: ${ENGINE(version)}; ` +
  "NFR-PRF-02 rule E0: key LATE iff EventTimingEnd > D = ts_j + R + F, F = R when R >= 16 ms (D = ts_j + 2R) and 1000/60 ms when R < 16 ms (R = median rAF delta over 120 frames, measured per run, printed as R=); " +
  "VALIDITY: R is measured again at the end of each case and a move over 5% rejects it; a run with R < 16 ms has NO VERDICT and is not a gate figure, one with R > 17 ms is not a gate figure; " +
  "ABSENT KEY: no Event Timing entry >= 16 ms means presented in < 16 ms, scored ON TIME and counted in 'on time by absence', with the worst margin (D - t - 16) reported; " +
  "PER-KEY INVARIANTS: a key with any Event Timing entry must have its keydown entry, and its entry ends must lie within 8 ms, else the run is rejected; " +
  "VERDICT: PASS iff on-time share >= bar at -4, 0 and +4 ms threshold shifts, FAIL iff < bar at all, else INDETERMINATE (not a pass); " +
  "WARM-UP: none (warm-up 0), every key counts.";

/** R, F and the limit, on every result line; on a fast screen the stricter figure beside the ruled one. */
const deadlines = (m: RunSummary) => {
  const R = m.refreshIntervalMs;
  const F = m.frameBudgetMs;
  if (R === undefined || F === undefined) return "";
  let text = `R=${R.toFixed(2)} ms, F=${F.toFixed(2)} ms, D=ts_j+${(R + F).toFixed(1)} ms; `;
  if (R > 17) text += "R above 17 ms: not a gate figure; ";
  if (R < 16 && m.firstFrame) {
    text += `NEITHER FIGURE DECIDES: the shares below are by the 60 Hz limit; by the first frame of this screen (ts_j+${(2 * R).toFixed(1)} ms) on time @-4/0/+4 ms = ${m.firstFrame.map(pct).join("/")}, ` +
      `an upper bound, as a key with no entry is counted on time there though it may be up to ${(16 - R).toFixed(1)} ms late; `;
  }
  return text;
};

export const fmt = (m: RunSummary) =>
  deadlines(m) + `warm-up 0; on time @-4/0/+4 ms = ${pct(m.onTimeAtMinus4)}/${pct(m.onTimeAtZero)}/${pct(m.onTimeAtPlus4)}; ` +
  `${m.scoredOnTimeByAbsence}/${m.n} on time by absence of an Event Timing entry; ${m.staleAnchors} stale anchors (phase >= 1R); ` +
  `worst absent-key margin ${m.worstAbsentMarginMs === null ? "n/a" : m.worstAbsentMarginMs.toFixed(1) + " ms"}; ` +
  `widest entry-end spread ${m.widestSpreadMs.toFixed(1)} ms (limit 8); verdict ${m.verdict}`;
