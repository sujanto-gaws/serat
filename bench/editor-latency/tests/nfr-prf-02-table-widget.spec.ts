// NFR-PRF-02: what a drawn, formatted Markdown table costs (task #448; FR-EDT-02, C-06). Report only, rule E0
// (see measure.ts). Playwright project "scenarios" (depends on "controls").
//
//   table-redraw  500 rows x 3 columns of inline formatting and links. The ArrowLeft that takes the caret out of
//                 the table's first line draws the whole table again: key to paint.
//   table-typing  keys typed in the heading above that table while it is drawn.
import os from "node:os";
import { test, expect } from "@playwright/test";
import { installCapture, runKeystrokes, p95FramesToPaint, percentOnTime } from "./measure";
import { SUBJECT_MIN_ON_TIME, SUBJECT_KEYS } from "./arms";
import { openNoteForLatencyTest, buildFixtureNote, FIXTURE_NOTE_LINE_COUNT } from "./subject";
import { ENGINE, RULE_STATEMENT, fmt, pct } from "./report";

const SUBJECT_LABEL = process.env.SERAT_SUBJECT_LABEL ?? "unlabelled build";
const ROWS = 500;
const REDRAWS = 30;

const HEAD = [
  "## Section 0",
  "",
  "| a | b | c |",
  "|---|---|---|",
  ...Array.from({ length: ROWS }, (_, i) => `| **bold** row ${i} | *it* ~~gone~~ ==hi== \`code ${i}\` | [[Note ${i % 97}\\|n]] https://x.example/${i} |`),
  "",
];
const NOTE = [...HEAD, ...buildFixtureNote(FIXTURE_NOTE_LINE_COUNT - HEAD.length).split("\n")].join("\n");

/** Nearest-rank percentile. */
const rank = (v: number[], p: number) => [...v].sort((a, b) => a - b)[Math.max(0, Math.ceil(p * v.length) - 1)];

test.beforeAll(async ({ browser }) => { console.log(RULE_STATEMENT(browser.version())); });

test("NFR-PRF-02 scenario [table-500]: a formatted table drawn again, and typing above it", async ({ page }) => {
  test.setTimeout(600_000);
  const subject = await openNoteForLatencyTest(page, { text: NOTE });
  try {
    await expect(subject.editor.locator("table.serat-table-widget td").first()).toBeAttached({ timeout: 10_000 });
    const { refreshIntervalMs } = await installCapture(page);
    await subject.editor.focus();
    await page.evaluate(() => {
      (window as any).__toPaint = [];
      document.addEventListener("keydown", (e) => {
        if (e.isTrusted && e.key === "ArrowLeft") requestAnimationFrame(() => setTimeout(() => (window as any).__toPaint.push(performance.now() - e.timeStamp), 0));
      }, true);
    });
    // To the blank line above the table: ArrowRight then enters it and reveals it.
    await page.keyboard.press("ArrowDown");
    for (let i = 0; i < REDRAWS; i++) {
      await page.keyboard.press("ArrowRight");
      await expect(subject.editor.locator("table.serat-table-widget td")).toHaveCount(0);
      await page.keyboard.press("ArrowLeft");
      await expect(subject.editor.locator("table.serat-table-widget td").first()).toBeAttached();
      await page.waitForTimeout(150);
    }
    const redraw = await page.evaluate(() => (window as any).__toPaint as number[]);
    expect(redraw.length).toBe(REDRAWS);
    // Into the heading, a blank line away from the table: text typed next to it would be part of it.
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("End");
    const typed = await runKeystrokes(page, subject.editor, SUBJECT_KEYS, { cadence: { kind: "swept", seed: 1 }, bar: SUBJECT_MIN_ON_TIME });
    console.log(
      `SCENARIO ${SUBJECT_LABEL} [table-500] report-only; ${ROWS} rows x 3 columns, R=${refreshIntervalMs.toFixed(2)}, ` +
        `load average ${os.loadavg().map((x) => x.toFixed(1)).join("/")} on ${os.cpus().length} CPUs, ${ENGINE(page.context().browser()?.version())}: ` +
        `redraw, key to paint p50 ${rank(redraw, 0.5).toFixed(1)} / p95 ${rank(redraw, 0.95).toFixed(1)} ms (n=${redraw.length}); ` +
        `typing in the heading above ${fmt(typed.summary)}; ${pct(percentOnTime(typed.scores))} on time, p95 frames=${p95FramesToPaint(typed.scores)}`,
    );
  } finally {
    await subject.close();
  }
});
