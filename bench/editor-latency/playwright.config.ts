// NFR-PRF-02 budget harness config. Task #11 (P1/test).
//
// The harness itself fetches nothing (a test harness has no business phoning out). In the development
// container the browser is provisioned once at a fixed path and `executablePath` points at it. In CI the
// `editor-latency` job runs `npx playwright install chromium` as a step OUTSIDE the harness, and the
// fallback below selects that install's FULL Chromium (channel "chromium", new headless), never the old
// `chromium-headless-shell` Playwright would otherwise pick: both report the same version string, so the
// browser mode is put on every result line (SERAT_BROWSER, read by tests/report.ts). Override with
// PW_CHROMIUM_PATH to run anywhere else.
import { existsSync } from "node:fs";
import { defineConfig, devices } from "@playwright/test";

const chromiumPath =
  process.env.PW_CHROMIUM_PATH ?? (existsSync("/opt/pw-browsers/chromium") ? "/opt/pw-browsers/chromium" : undefined);

// SERAT_BROWSER is derived here, never set by hand. Inherited by the worker processes, which is where the specs print.
process.env.SERAT_BROWSER = chromiumPath ? `executablePath ${chromiumPath}` : "channel chromium (Playwright install, new headless)";

const chromiumUse = {
  ...devices["Desktop Chrome"],
  launchOptions: chromiumPath ? { executablePath: chromiumPath } : { channel: "chromium" as const },
};

export default defineConfig({
  workers: 1, // timed specs must not share the machine with each other or with the unit spec
  forbidOnly: !!process.env.CI,
  testDir: "./tests",
  timeout: 60_000,
  // Task #221: a stalled run must end inside Playwright, which then prints the tests that were running, rather
  // than at the CI job timeout with no log (budgets run 465 hung 56 min). The longest normal run is the scenarios
  // step with its unit and controls dependencies: about 26 min on a hosted runner (17 measured before task #290,
  // plus about 9 estimated for its sq widget scenarios). Override: SERAT_GLOBAL_TIMEOUT_MS.
  globalTimeout: Number(process.env.SERAT_GLOBAL_TIMEOUT_MS ?? 40 * 60_000),
  fullyParallel: false, // latency sampling shares one browser instance deliberately
  retries: 0, // a budget harness that retries away a slow run is not a budget harness
  reporter: [["list"], ["json", { outputFile: "out/results.json" }]],
  use: {
    trace: "off", // tracing screenshots load the page being timed
  },
  projects: [
    // Task #480: how the harness reached a WebView2 window, and what that window is. Only with SERAT_WEBVIEW2_HOST.
    { name: "attach", testMatch: /webview2-attach\.spec\.ts/ },
    { name: "unit", testMatch: /measure\.unit\.spec\.ts/, use: chromiumUse },
    { name: "controls", testMatch: /nfr-prf-02-controls\.spec\.ts/, dependencies: ["unit"], use: chromiumUse },
    // The gate: `npx playwright test --project=subject` runs unit, then controls, then subject; a failing
    // control skips the subject tests. `--no-deps` skips the controls; never use it for a gated run (`-g` does not bypass them).
    { name: "subject", testMatch: /nfr-prf-02-subject\.spec\.ts/, dependencies: ["controls"], use: chromiumUse },
    // Task #61: the other §9.3 scenarios and the CRLF / BOM+CRLF fixture variants. Report only; same controls gate.
    // Task #290: the fenced sq block widget's draw cost runs in the same step, on the same terms. So does a formatted
    // table's (#448).
    { name: "scenarios", testMatch: /nfr-prf-02-(scenarios|sq-widget|table-widget)\.spec\.ts/, dependencies: ["controls"], use: chromiumUse },
    // Task #480: end of the note without the scroll margins. Report only; run last.
    { name: "margins", testMatch: /nfr-prf-02-margins\.spec\.ts/, dependencies: ["controls"], use: chromiumUse },
    // Task #61: the real-IPC arm (needs the editor_ipc_bridge example binary). Report only.
    { name: "real-ipc", testMatch: /nfr-prf-02-real-ipc\.spec\.ts/, dependencies: ["controls"], use: chromiumUse },
    // Task #369: theme-switch cost and the first frame's ground colour, about 30 s. Report only.
    { name: "theme", testMatch: /theme-cost\.spec\.ts/, use: chromiumUse },
    // Task #410: the crowded status strip's layout, on the committed bundle. Gates (ci.yml job strip-layout).
    // Task #370: the type warning bar's layout runs with it, so that the same CI job holds it.
    { name: "strip", testMatch: /(strip-layout|type-warnings)\.spec\.ts/, use: chromiumUse },
    // Task #219, TC-247: where the page's start-up points are, on the committed bundle.
    { name: "points", testMatch: /startup-points\.spec\.ts/, use: chromiumUse },
    // Tasks #439, #440: following a link with real mouse gestures, on the committed bundle. No timing is asserted.
    // Gates (ci.yml job strip-layout).
    { name: "follow", testMatch: /follow-link\.spec\.ts/, use: chromiumUse },
  ],
});
