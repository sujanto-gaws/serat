// NFR-PRF-02, the comparison without the scroll margins (task #480; architecture 9.3, *The run on the reference
// machine*, point 3). Playwright project "margins". One case: end of the note, strict cadence, 500 keys, REPORT
// ONLY. It runs last and neither its figure nor a failure of it holds anything up.
//
// The stall was seen with the caret's line flush with the lower edge of the scroller (headless Chromium, #42).
// No second bundle: a style rule in the editor's shadow root sets the bottom padding of `.cm-content` to 0, so at
// the end of the note nothing is left to scroll and the 48 px margin has no effect. The case checks the line is
// within 1 px of the edge, and says "not reproduced" when it is not.
import os from "node:os";
import { test, expect } from "./webview2";
import type { Locator } from "@playwright/test";
import { installCapture, runKeystrokes, percentOnTime, p95FramesToPaint } from "./measure";
import { SUBJECT_MIN_ON_TIME, SUBJECT_KEYS } from "./arms";
import { openNoteForLatencyTest } from "./subject";
import { ENGINE, RULE_STATEMENT, fmt, pct } from "./report";

const SUBJECT_LABEL = process.env.SERAT_SUBJECT_LABEL ?? "unlabelled build";

test.beforeAll(async ({ browser }) => { console.log(RULE_STATEMENT(browser.version())); });

/** Pixels from the bottom of the caret's line to the lower edge of the scroller's visible area. */
const gap = (editor: Locator) =>
  editor.evaluate((el) => {
    const root = el.getRootNode() as ShadowRoot;
    const sel = (root as unknown as { getSelection?: () => Selection | null }).getSelection?.() ?? null;
    const n = sel?.focusNode ?? null;
    const line = (n && (n.nodeType === 1 ? (n as Element) : n.parentElement))?.closest(".cm-line");
    const scroller = root.querySelector(".cm-scroller") as HTMLElement | null;
    if (!line || !scroller) return null;
    return scroller.getBoundingClientRect().top + scroller.clientHeight - line.getBoundingClientRect().bottom;
  });

test("NFR-PRF-02 report only [end, no scroll margins]: the caret's line flush with the lower edge", async ({ page }) => {
  test.setTimeout(420_000);
  const subject = await openNoteForLatencyTest(page);
  try {
    await subject.editor.evaluate((el) => {
      const style = document.createElement("style");
      style.textContent = ".cm-content { padding-bottom: 0 !important; }";
      (el.getRootNode() as ShadowRoot).appendChild(style);
    });
    const { refreshIntervalMs } = await installCapture(page);
    await subject.editor.focus();
    await page.keyboard.press("Control+End");
    await new Promise((r) => setTimeout(r, 600));
    await page.keyboard.press("Control+End");
    await new Promise((r) => setTimeout(r, 600));
    const before = await gap(subject.editor);
    expect(before, "the caret's line and the scroller were found").not.toBeNull();
    const { scores, summary } = await runKeystrokes(page, subject.editor, SUBJECT_KEYS, { cadence: { kind: "strict" }, bar: SUBJECT_MIN_ON_TIME });
    const after = await gap(subject.editor);
    const flush = Math.abs(before!) <= 1 && after !== null && Math.abs(after) <= 1;
    console.log(
      `MARGINS ${SUBJECT_LABEL} [end, strict, bottom padding 0] report only, ${flush ? "condition reproduced" : "NOT REPRODUCED: the caret's line was not flush with the edge"} ` +
        `(gap ${before!.toFixed(1)} px before, ${after === null ? "?" : after.toFixed(1)} px after); n=${SUBJECT_KEYS}, R=${refreshIntervalMs.toFixed(2)}, ` +
        `load average ${os.loadavg().map((x) => x.toFixed(1)).join("/")} on ${os.cpus().length} CPUs, ${ENGINE(page.context().browser()?.version())}: ` +
        `${fmt(summary)}; ${pct(percentOnTime(scores))} on time, p95 frames=${p95FramesToPaint(scores)}`,
    );
  } finally {
    await subject.close();
  }
});
