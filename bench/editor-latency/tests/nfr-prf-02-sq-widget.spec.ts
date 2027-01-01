// NFR-PRF-02: what the fenced `sq` block widget's draw costs the keystroke (task #290, after #288).
// Serves NFR-PRF-02, FR-STR-10, US-11..13, C-06. Honours ADR-0019 (report only until a hosted sitting) and ADR-0010
// (the answer is the shape of one capped statement: at most 500 rows). Rule E0, see measure.ts.
//
// Playwright project "scenarios" (depends on "controls"). `query` is answered by the harness (no Tauri, no index):
// the figures are the widget's draw, not the query's run time.
//
// Task #319: a table of more than 30 lines is windowed, so "all rows" below means the window is filled: the
// table says its row count, rows are in it and no draw is under way (`drawnRows`).
//
//   sq-cached-100  100 rows x 5 columns = 500 cells, cached. The widget draws it in chunks (task #309,
//                  `DRAW_INLINE_CELLS`): the measured key is the ArrowLeft that takes the caret out of the fence,
//                  which paints the header and the reserved room. The time to the last row is printed beside it.
//                  The ArrowRight that reveals the source draws no table and is printed beside it for comparison.
//   sq-fresh-500   500 rows x 5 columns = 2500 cells, drawn in chunks after the answer arrives. "First paint" is
//                  the header and reserved room; the time to the last row, and a key sent at a random moment of the
//                  draw, are printed beside it (the `COMPLETE` lines).
//                  (1) first paint: a new block shows "Running query", the answer is released by the harness and one
//                      key is sent at once, so that key meets the draw;
//                  (2) typing with the table in view while `index://changed` brings a different answer every second;
//                  (3) the same typing with no redraw, the comparison that says how much of (2) is the draw.
//
// "to paint" is measured in the page: from the key's `timeStamp` (or the release of the answer) to the task that
// follows the next animation frame. It includes the wait for that frame (0 to R).
import os from "node:os";
import { test, expect } from "./webview2";
import { type Page } from "@playwright/test";
import { installCapture, judge, runKeystrokes, p95FramesToPaint, percentOnTime, mulberry32, type Cadence, type KeystrokeScore, type RunSummary } from "./measure";
import { SUBJECT_MIN_ON_TIME, SUBJECT_KEYS } from "./arms";
import { openNoteForLatencyTest, buildFixtureNote, FIXTURE_NOTE_LINE_COUNT } from "./subject";
import { caretLineText } from "./caret";
import { ENGINE, RULE_STATEMENT, fmt, pct } from "./report";

const SUBJECT_LABEL = process.env.SERAT_SUBJECT_LABEL ?? "unlabelled build";
const COLUMNS = 5;
/** First-paint samples per cadence: each one reopens the note, so fewer than the 500 typed keys. */
const FIRST_PAINTS = 50;
const REDRAW_EVERY_MS = 1000;

// Heading, blank line (where the caret waits), the fence, then the usual fixture: 5,000 lines in all.
const HEAD = ["## Section 0", "", "```sq", 'table status, due, priority, owner from "bench"', "```", ""];
const NOTE = [...HEAD, ...buildFixtureNote(FIXTURE_NOTE_LINE_COUNT - HEAD.length).split("\n")].join("\n");

const WIDGET = '[data-testid="serat-editor"] .serat-query';
/** The rows of a windowed table of `rows` rows whose draw has ended. */
const drawnRows = (rows: number) => `.serat-query-body:not([aria-busy]) table[aria-rowcount="${rows + 1}"] tr[data-line]`;
/** Waits for the draw to end, and asserts that only a window of the rows is in the DOM. */
async function expectDrawn(page: Page, rows: number, timeout?: number): Promise<void> {
  await expect(page.locator(`${WIDGET} ${drawnRows(rows)}`).first()).toBeAttached({ timeout });
  expect(await page.locator(`${WIDGET} ${drawnRows(rows)}`).count()).toBeLessThan(60);
}
const CADENCES: [string, Cadence][] = [["strict", { kind: "strict" }], ["swept", { kind: "swept", seed: 1 }]];

interface Mock { rows: number; gated: boolean; calls: number; release: (() => void) | null; releasedAt: number; paintMs: number | null }
type Win = { __mock: Mock; __toPaint: number[]; __SERAT_STUB_EMIT__: (e: string, p: unknown) => void; __seratBenchOpenNote: (t: string, p?: string) => void };

/** Installs the mocked `query`. Each call answers differently (the run number is in the first cell), so a re-run
 * redraws the whole view. With `gated` the answer waits for `release()`. */
async function installQueryMock(page: Page, rows: number): Promise<void> {
  await page.addInitScript(({ rows, columns }) => {
    const mock: Mock = { rows, gated: false, calls: 0, release: null, releasedAt: 0, paintMs: null };
    const answer = () => ({
      columns: [["title", "text"], ["status", "text"], ["due", "date"], ["priority", "num"], ["owner", "any"]]
        .slice(0, columns).map(([name, kind]) => ({ name, kind })),
      rows: Array.from({ length: mock.rows }, (_, i) => ({
        source: { path: `bench/Note ${i}.md`, patchable: true },
        task_id: null,
        group: null,
        date: null,
        cells: [`Note ${i}`, i === 0 ? `run ${mock.calls}` : ["todo", "doing", "done"][i % 3], `2026-${String((i % 12) + 1).padStart(2, "0")}-15`, i % 7, `[[Person ${i % 19}]]`]
          .slice(0, columns).map((value) => ({ value, anchor: null })),
      })),
      view: { kind: "table", grouped: false, dated: false },
      truncated: false,
      warnings: [],
    });
    const w = window as unknown as Win & { __SERAT_STUB_QUERY__: () => Promise<unknown> };
    w.__mock = mock;
    w.__toPaint = [];
    w.__SERAT_STUB_QUERY__ = () => {
      mock.calls++;
      if (!mock.gated) return Promise.resolve(answer());
      return new Promise((resolve) => {
        mock.release = () => {
          mock.release = null;
          const value = answer();
          mock.releasedAt = performance.now();
          mock.paintMs = null;
          (mock as any).completeMs = null;
          resolve(value);
          const roots = () => [...document.querySelectorAll("*")].map((el) => el.shadowRoot).filter(Boolean) as ShadowRoot[];
          let root: ShadowRoot | undefined;
          const tick = () => {
            root ??= roots().find((r) => r.querySelector(".serat-query"));
            const done = (root ?? document).querySelector(`.serat-query-body:not([aria-busy]) table[aria-rowcount="${mock.rows + 1}"] tr[data-line]`);
            if (done) setTimeout(() => ((mock as any).completeMs = performance.now() - mock.releasedAt), 0);
            else requestAnimationFrame(tick);
          };
          requestAnimationFrame(tick);
          requestAnimationFrame(() => setTimeout(() => { mock.paintMs = performance.now() - mock.releasedAt; }, 0));
        };
      });
    };
  }, { rows, columns: COLUMNS });
}

const open = (page: Page, path: string) =>
  page.evaluate(({ t, p }) => (window as unknown as Win).__seratBenchOpenNote(t, p), { t: NOTE, p: path });

/** Puts the caret on the blank line above the fence (asserted empty), by keyboard from the start of the document. */
async function caretAboveFence(page: Page, editor: import("@playwright/test").Locator): Promise<void> {
  await editor.focus();
  await page.keyboard.press("ArrowDown");
  expect(await caretLineText(editor), "the caret is on the blank line above the fence").toBe("");
}

/** Records, for every trusted keydown of `key`, the time to the paint that follows it. */
const watchToPaint = (page: Page, key: string) =>
  page.evaluate((key) => {
    document.addEventListener("keydown", (e) => {
      if (!e.isTrusted || e.key !== key) return;
      requestAnimationFrame(() => setTimeout(() => (window as unknown as Win).__toPaint.push(performance.now() - e.timeStamp), 0));
    }, true);
  }, key);

const frameCount = (page: Page) => page.evaluate(() => (window as any).__seratCapture.frames.length as number);
const longestFrameSince = (page: Page, from: number) =>
  page.evaluate((from) => {
    const f = (window as any).__seratCapture.frames as number[];
    let max = 0;
    for (let i = Math.max(from, 1); i < f.length; i++) max = Math.max(max, f[i] - f[i - 1]);
    return max;
  }, from);

/** Scores the given subset of the run's keydowns (indices counted from `keys0`) with the page's own rule E0. */
async function scoreKeys(page: Page, keys0: number, offset: number, step: number): Promise<{ scores: KeystrokeScore[]; summary: RunSummary }> {
  return page.evaluate(({ keys0, offset, step, bar }) => {
    const w = window as any;
    const cap = w.__seratCapture;
    for (const e of w.__seratObs.takeRecords()) cap.entries.push({ name: e.name, startTime: e.startTime, duration: e.duration });
    const times = (cap.keydowns.slice(keys0) as number[]).filter((_, i) => i % step === offset);
    cap.ns.assertRefreshIntervalStable(cap.R, cap.ns.medianRefreshInterval(cap.frames.slice(-121)));
    const scores = cap.ns.scoreAll(cap.frames, cap.entries, times, cap.R);
    return { scores, summary: cap.ns.summarise(scores, bar, cap.R) };
  }, { keys0, offset, step, bar: SUBJECT_MIN_ON_TIME });
}

/** Nearest-rank percentile. */
const rank = (v: number[], p: number) => [...v].sort((a, b) => a - b)[Math.max(0, Math.ceil(p * v.length) - 1)];
const ms = (v: number[]) => `p50 ${rank(v, 0.5).toFixed(1)} / p95 ${rank(v, 0.95).toFixed(1)} / max ${Math.max(...v).toFixed(1)} ms (n=${v.length})`;
/** Keydown to presentation from Event Timing; a key with no entry was presented in under 16 ms. */
function keyMs(scores: KeystrokeScore[]): string {
  const v = scores.map((s) => (s.etEnd === null ? 0 : s.etEnd - s.t));
  const show = (x: number) => (x === 0 ? "<16" : x.toFixed(0));
  return `key latency p50 ${show(rank(v, 0.5))} / p95 ${show(rank(v, 0.95))} / max ${show(Math.max(...v))} ms`;
}
const e0 = (scores: KeystrokeScore[], summary: RunSummary) =>
  `${fmt(summary)}; ${pct(percentOnTime(scores))} on time, p95 frames=${p95FramesToPaint(scores)}`;
const where = (rs: number[], version: string | undefined) =>
  `R=${rs.map((r) => r.toFixed(2)).join("/")}, load average ${os.loadavg().map((x) => x.toFixed(1)).join("/")} on ${os.cpus().length} CPUs, ${ENGINE(version)}`;

/** A fresh page on the sq note with the widget drawn and capture installed. */
async function drawn(page: Page, rows: number, subject: { editor: import("@playwright/test").Locator }) {
  await page.reload();
  await page.waitForFunction(() => typeof (window as unknown as Win).__seratBenchOpenNote === "function", null, { timeout: 10_000 });
  await open(page, "__bench__.md");
  await subject.editor.getByText("Section 0").first().waitFor({ timeout: 10_000 });
  await expectDrawn(page, rows, 10_000);
  const { refreshIntervalMs } = await installCapture(page);
  await caretAboveFence(page, subject.editor);
  await new Promise((r) => setTimeout(r, 600));
  return refreshIntervalMs;
}

test.beforeAll(async ({ browser }) => { console.log(RULE_STATEMENT(browser.version())); });

test.describe("sq block widget", () => {
  test("NFR-PRF-02 scenario [sq-cached-100]: the caret leaves a fence whose 100-row answer is cached; >= 95% painted in the first frame", async ({ page }) => {
    test.setTimeout(600_000);
    const rows = 100;
    console.log("SCENARIO-PROGRESS [sq-cached-100] started");
    const startedAt = Date.now();
    await installQueryMock(page, rows);
    const subject = await openNoteForLatencyTest(page, { text: NOTE });
    try {
      const version = page.context().browser()?.version();
      const rs: number[] = [];
      const lines: string[] = [];
      const verdicts: string[] = [];
      for (const [label, cadence] of CADENCES) {
        const R = await drawn(page, rows, subject);
        rs.push(R);
        // The claim of the scenario, asserted before any key is scored: inside hides the table, leaving redraws it from the cache.
        await page.keyboard.press("ArrowRight");
        await expect(page.locator(WIDGET)).toHaveCount(0);
        await page.keyboard.press("ArrowLeft");
        await expectDrawn(page, rows);
        await new Promise((r) => setTimeout(r, 600));
        const calls = await page.evaluate(() => (window as unknown as Win).__mock.calls);
        await watchToPaint(page, "ArrowLeft");
        const keys0 = await page.evaluate(() => (window as any).__seratCapture.keydowns.length as number);
        const frames0 = await frameCount(page);
        const next = cadence.kind === "swept" ? mulberry32(cadence.seed) : () => 0;
        for (let i = 0; i < SUBJECT_KEYS; i++) {
          for (const key of ["ArrowRight", "ArrowLeft"]) {
            await page.keyboard.press(key);
            await new Promise((r) => setTimeout(r, 100 + next() * R));
          }
        }
        await new Promise((r) => setTimeout(r, 500));
        const longest = await longestFrameSince(page, frames0);
        const leave = await scoreKeys(page, keys0, 1, 2);
        const reveal = await scoreKeys(page, keys0, 0, 2);
        const toPaint = await page.evaluate(() => (window as unknown as Win).__toPaint);
        expect(leave.scores.length).toBe(SUBJECT_KEYS);
        expect(toPaint.length).toBe(SUBJECT_KEYS);
        expect(await page.evaluate(() => (window as unknown as Win).__mock.calls), "no query ran: every draw came from the cache").toBe(calls);
        await expectDrawn(page, rows);
        // After the scored keys, so that they start cold (no warm-up).
        const complete: number[] = [];
        for (let i = 0; i < 30; i++) {
          await page.keyboard.press("ArrowRight");
          await expect(page.locator(WIDGET)).toHaveCount(0);
          await page.evaluate((done) => {
            const w = window as any;
            w.__complete = null;
            document.addEventListener("keydown", (e) => {
              const root = ((w.__root ??= [...document.querySelectorAll("*")].map((el) => el.shadowRoot).find((r) => r?.querySelector(".cm-editor"))) as ShadowRoot);
              const tick = () => {
                if (root.querySelector(`.serat-query ${done}`)) setTimeout(() => (w.__complete = performance.now() - e.timeStamp), 0);
                else requestAnimationFrame(tick);
              };
              requestAnimationFrame(tick);
            }, { capture: true, once: true });
          }, drawnRows(rows));
          await page.keyboard.press("ArrowLeft");
          await expectDrawn(page, rows);
          await page.waitForFunction(() => (window as any).__complete !== null);
          complete.push(await page.evaluate(() => (window as any).__complete));
        }
        console.log(`COMPLETE ${SUBJECT_LABEL} [sq-cached-100] ${label}: key to all rows painted ${ms(complete)}`);
        verdicts.push(leave.summary.verdict);
        lines.push(`${label}: leave+draw ${e0(leave.scores, leave.summary)}; ${keyMs(leave.scores)}; to paint ${ms(toPaint)}; longest frame ${longest.toFixed(1)} ms; reveal (no table) ${pct(percentOnTime(reveal.scores))} on time, ${keyMs(reveal.scores)}`);
      }
      console.log(`SCENARIO ${SUBJECT_LABEL} [sq-cached-100] report-only; ${rows} rows x ${COLUMNS} columns, ${where(rs, version)}: ${lines.join(" | ")}`);
      judge(Math.min(...rs), () => expect(verdicts, "every cadence must be PASS").toEqual(["PASS", "PASS"]));
    } finally {
      console.log(`SCENARIO-PROGRESS [sq-cached-100] finished in ${Math.round((Date.now() - startedAt) / 1000)} s`);
      await subject.close();
    }
  });

  test("NFR-PRF-02 scenario [sq-fresh-500]: a 500-row answer arrives and is painted; keys typed with the table in view", async ({ page }) => {
    test.setTimeout(600_000);
    const rows = 500;
    console.log("SCENARIO-PROGRESS [sq-fresh-500] started");
    const startedAt = Date.now();
    await installQueryMock(page, rows);
    const subject = await openNoteForLatencyTest(page, { text: NOTE });
    try {
      const version = page.context().browser()?.version();
      const rs: number[] = [];
      const lines: string[] = [];
      const verdicts: string[] = [];
      for (const [label, cadence] of CADENCES) {
        const R = await drawn(page, rows, subject);
        rs.push(R);
        const next = cadence.kind === "swept" ? mulberry32(cadence.seed) : () => 0;

        // (1) First paint. A new path is a new cache key, so the block starts from "Running query".
        const paints: number[] = [];
        const keys0 = await page.evaluate(() => (window as any).__seratCapture.keydowns.length as number);
        let longestFirst = 0; // over the release-to-paint windows only, not the note opens between them
        const releases: number[] = [];
        const completes: number[] = [];
        for (let i = 0; i < FIRST_PAINTS; i++) {
          await page.evaluate(() => { (window as unknown as Win).__mock.gated = true; });
          await open(page, `first-${label}-${i}.md`);
          await page.waitForFunction(() => (window as unknown as Win).__mock.release !== null, null, { timeout: 10_000 });
          await expect(page.locator(WIDGET)).toContainText("Running query");
          await subject.editor.focus();
          await new Promise((r) => setTimeout(r, 150 + next() * R));
          const released = await frameCount(page);
          await page.evaluate(() => { setTimeout(() => (window as unknown as Win).__mock.release!(), 0); });
          await page.keyboard.press("x");
          await page.waitForFunction(() => (window as unknown as Win).__mock.paintMs !== null, null, { timeout: 10_000 });
          const got = await page.evaluate(() => { const m = (window as unknown as Win).__mock; return { at: m.releasedAt, ms: m.paintMs! }; });
          longestFirst = Math.max(longestFirst, await longestFrameSince(page, released));
          releases.push(got.at);
          paints.push(got.ms);
          await expectDrawn(page, rows);
          await page.waitForFunction(() => (window as any).__mock.completeMs !== null);
          completes.push(await page.evaluate(() => (window as any).__mock.completeMs));
          await new Promise((r) => setTimeout(r, 300));
        }
        const met = await scoreKeys(page, keys0, 0, 1);
        expect(met.scores.length).toBe(FIRST_PAINTS);
        const inside = met.scores.filter((s, i) => s.t >= releases[i] && s.t <= releases[i] + paints[i]).length;

        // (1b) #309: a key at a random moment of the chunked draw.
        const mid0 = await page.evaluate(() => (window as any).__seratCapture.keydowns.length as number);
        const span = rank(completes, 0.5);
        const rnd = mulberry32(7);
        for (let i = 0; i < FIRST_PAINTS; i++) {
          await page.evaluate(() => { (window as unknown as Win).__mock.gated = true; });
          await open(page, `mid-${label}-${i}.md`);
          await page.waitForFunction(() => (window as unknown as Win).__mock.release !== null, null, { timeout: 10_000 });
          await subject.editor.focus();
          await new Promise((r) => setTimeout(r, 150));
          await page.evaluate(() => { (window as unknown as Win).__mock.release!(); });
          await new Promise((r) => setTimeout(r, rnd() * span * 0.8));
          await page.keyboard.press("x");
          await page.waitForFunction(() => (window as any).__mock.completeMs !== null, null, { timeout: 10_000 });
          await new Promise((r) => setTimeout(r, 200));
        }
        const mid = await scoreKeys(page, mid0, 0, 1);
        console.log(`COMPLETE ${SUBJECT_LABEL} [sq-fresh-500] ${label}: answer to all rows painted ${ms(completes)}; key mid-draw ${keyMs(mid.scores)}; ${e0(mid.scores, mid.summary)} (n=${mid.scores.length})`);

        // (2) Typing above the table while the index changes under it.
        await page.evaluate(() => { (window as unknown as Win).__mock.gated = false; });
        await open(page, `typing-${label}.md`);
        await expectDrawn(page, rows, 10_000);
        await caretAboveFence(page, subject.editor);
        await new Promise((r) => setTimeout(r, 600));
        const calls0 = await page.evaluate((every) => {
          const w = window as unknown as Win & { __timer: number };
          w.__timer = window.setInterval(() => w.__SERAT_STUB_EMIT__("index://changed", { vault_id: "bench-vault-id" }), every);
          return w.__mock.calls;
        }, REDRAW_EVERY_MS);
        const frames1 = await frameCount(page);
        const typed = await runKeystrokes(page, subject.editor, SUBJECT_KEYS, { cadence, bar: SUBJECT_MIN_ON_TIME });
        const longestTyped = await longestFrameSince(page, frames1);
        const redraws = await page.evaluate((c) => {
          const w = window as unknown as Win & { __timer: number };
          window.clearInterval(w.__timer);
          return w.__mock.calls - c;
        }, calls0);
        expect(redraws, "the index events re-ran the query").toBeGreaterThan(10);
        await expect(page.locator(WIDGET)).toContainText(/run \d+/);

        // (3) The comparison: the same caret, the same table in view, no index event.
        await new Promise((r) => setTimeout(r, 1000));
        const still = await runKeystrokes(page, subject.editor, SUBJECT_KEYS, { cadence, bar: SUBJECT_MIN_ON_TIME });
        verdicts.push(typed.summary.verdict);
        lines.push(`${label}: first paint, answer to paint ${ms(paints)}; longest frame ${longestFirst.toFixed(1)} ms; key sent as it arrives (${inside}/${FIRST_PAINTS} landed inside the draw) ${keyMs(met.scores)}, ${pct(percentOnTime(met.scores))} on time; typing with ${redraws} redraws, one per ${REDRAW_EVERY_MS} ms: ${e0(typed.scores, typed.summary)}; ${keyMs(typed.scores)}; longest frame ${longestTyped.toFixed(1)} ms; typing with no redraw ${pct(percentOnTime(still.scores))} on time (${still.summary.verdict}), ${keyMs(still.scores)}`);
      }
      console.log(`SCENARIO ${SUBJECT_LABEL} [sq-fresh-500] report-only; ${rows} rows x ${COLUMNS} columns, ${where(rs, version)}: ${lines.join(" | ")}`);
      judge(Math.min(...rs), () => expect(verdicts, "typing with redraws: every cadence must be PASS").toEqual(["PASS", "PASS"]));
    } finally {
      console.log(`SCENARIO-PROGRESS [sq-fresh-500] finished in ${Math.round((Date.now() - startedAt) / 1000)} s`);
      await subject.close();
    }
  });
});
