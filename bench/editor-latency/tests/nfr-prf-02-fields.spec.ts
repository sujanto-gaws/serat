// NFR-PRF-02: typing in a typed 5,000-line note dense with inline fields (task #366; inline-fields.md, the scenario
// `typed-note-fields-and-warnings`; FR-EDT-05, C-06). Report only, rule E0 (see measure.ts). Playwright project
// "scenarios". The warnings bar of type-warnings.md is not part of it: the stub's `note_warnings` answers nothing.
//
//   value-typing  keys typed at the end of a field's value, marks around.
//   popup         letters that open and narrow the field popup at a new line: key to paint.
import os from "node:os";
import { test, expect } from "@playwright/test";
import { installCapture, runKeystrokes, p95FramesToPaint, percentOnTime } from "./measure";
import { SUBJECT_MIN_ON_TIME, SUBJECT_KEYS } from "./arms";
import { openNoteForLatencyTest, FIXTURE_NOTE_LINE_COUNT } from "./subject";
import { ENGINE, RULE_STATEMENT, fmt, pct } from "./report";

const SUBJECT_LABEL = process.env.SERAT_SUBJECT_LABEL ?? "unlabelled build";
const ROUNDS = 20;
const field = (name: string, kind = "text") => ({ name, kind, list: false, required: false, values: null, default: null });
const TYPES = { types: [{ name: "project", fields: [field("status"), field("started", "date"), field("due", "date"), field("owner")] }], truncated: false };

const HEAD = ["---", "type: project", "---", "", "# Section 0", "", "status:: active", ""];
const NOTE = [
  ...HEAD,
  ...Array.from({ length: FIXTURE_NOTE_LINE_COUNT - HEAD.length }, (_, i) =>
    i % 2 ? "" : [`status:: active [due:: 2026-01-09] and (owner:: Ana ${i})`, `- [ ] ship ${i} [due:: 2026-02-01]`, `statsu:: x${i} with \`code:: no\` and [[Note ${i % 97}]]`][(i / 2) % 3]!),
].join("\n");

/** Nearest-rank percentile. */
const rank = (v: number[], p: number) => [...v].sort((a, b) => a - b)[Math.max(0, Math.ceil(p * v.length) - 1)];

test.beforeAll(async ({ browser }) => { console.log(RULE_STATEMENT(browser.version())); });

test("NFR-PRF-02 scenario [typed-note-fields]: typing among field marks, and the field popup", async ({ page }) => {
  test.setTimeout(600_000);
  const subject = await openNoteForLatencyTest(page, { text: NOTE, types: TYPES });
  try {
    // The marks and the popup are in the build under test only if it has them; the figures are printed either way.
    const marked = await subject.editor.locator(".serat-field-declared").count();
    const { refreshIntervalMs } = await installCapture(page);
    await subject.editor.focus();
    await page.keyboard.press("Control+Home");
    for (let i = 0; i < 6; i++) await page.keyboard.press("ArrowDown");
    await page.keyboard.press("End");
    const typed = await runKeystrokes(page, subject.editor, SUBJECT_KEYS, { cadence: { kind: "swept", seed: 1 }, bar: SUBJECT_MIN_ON_TIME });
    await page.evaluate(() => {
      (window as any).__toPaint = [];
      document.addEventListener("keydown", (e) => {
        if (e.isTrusted && e.key.length === 1) requestAnimationFrame(() => setTimeout(() => (window as any).__toPaint.push(performance.now() - e.timeStamp), 0));
      }, true);
    });
    let opened = 0;
    for (let i = 0; i < ROUNDS; i++) {
      await page.keyboard.press("Enter");
      await page.keyboard.press("Enter");
      for (const letter of "stat") {
        await page.keyboard.press(letter);
        await page.waitForTimeout(120);
      }
      opened += await page.locator(".cm-tooltip-autocomplete").count();
      await page.keyboard.press("Escape");
    }
    const popup = await page.evaluate(() => (window as any).__toPaint as number[]);
    if (marked > 0) expect(opened).toBeGreaterThan(0);
    console.log(
      `SCENARIO ${SUBJECT_LABEL} [typed-note-fields] report-only; ${FIXTURE_NOTE_LINE_COUNT} lines, marks in view ${marked}, popup seen ${opened}/${ROUNDS}, R=${refreshIntervalMs.toFixed(2)}, ` +
        `load average ${os.loadavg().map((x) => x.toFixed(1)).join("/")} on ${os.cpus().length} CPUs, ${ENGINE(page.context().browser()?.version())}: ` +
        `value typing ${fmt(typed.summary)}; ${pct(percentOnTime(typed.scores))} on time, p95 frames=${p95FramesToPaint(typed.scores)}; ` +
        `popup letters, key to paint p50 ${rank(popup, 0.5).toFixed(1)} / p95 ${rank(popup, 0.95).toFixed(1)} ms (n=${popup.length})`,
    );
  } finally {
    await subject.close();
  }
});
