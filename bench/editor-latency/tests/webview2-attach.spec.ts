// How the harness reached WebView2, and what it reached (task #480; NFR-PRF-02, NFR-PRF-08).
// Playwright project "attach", Windows with SERAT_WEBVIEW2_HOST only. No timing is judged here.
import { execFileSync } from "node:child_process";
import { test, expect } from "@playwright/test";
import { WEBVIEW2_HOST, startHost, VIEWPORT } from "./webview2";

/** wry's default arguments (wry 0.55.1, `create_environment`), which Serat's window runs with. */
const WRY_DEFAULT = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

test("the host window is reached through WebView2's own variable, which adds to wry's arguments", async () => {
  test.skip(!WEBVIEW2_HOST, "SERAT_WEBVIEW2_HOST is not set");
  const host = await startHost(WEBVIEW2_HOST!);
  try {
    const facts = await host.page.evaluate(() => ({
      width: window.innerWidth,
      height: window.innerHeight,
      scale: window.devicePixelRatio,
      screen: `${window.screen.width}x${window.screen.height}`,
      visibility: document.visibilityState,
    }));
    // The browser process's command line, read from Windows. Only whether the two arguments are in it is
    // printed: the rest names the profile folder.
    const script =
      "Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | " +
      `Where-Object { $_.CommandLine -like '*remote-debugging-port=${host.port}*' -and $_.CommandLine -notlike '*--type=*' } | ` +
      "ForEach-Object { $_.CommandLine }";
    const commandLine = execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8" });
    const portPassed = commandLine.includes(`--remote-debugging-port=${host.port}`);
    const wryKept = commandLine.includes(WRY_DEFAULT);
    console.log(`WebView2 ${host.browser.version()}: viewport ${facts.width}x${facts.height}, scale ${facts.scale}, screen ${facts.screen}, ${facts.visibility}; ` +
      `browser command line has the port: ${portPassed}, has wry's default arguments: ${wryKept}`);
    expect(portPassed, "the port from the environment variable reached the browser process").toBe(true);
    expect(wryKept, "the variable added to wry's arguments and did not replace them").toBe(true);

    // The refresh interval as every run measures it. Below 16 ms the harness rejects a run (architecture 9.3).
    // Measured here without the harness's guard, so that a fast screen is reported and not only refused.
    const refreshIntervalMs = await host.page.evaluate(() => new Promise<number>((resolve) => {
      const starts: number[] = [];
      const frame = (ts: number) => {
        starts.push(ts);
        if (starts.length <= 120) requestAnimationFrame(frame);
        else resolve(starts.slice(1).map((t, i) => t - starts[i]).sort((a, b) => a - b)[60]);
      };
      requestAnimationFrame(frame);
    }));
    console.log(`refresh interval R=${refreshIntervalMs.toFixed(2)} ms (${(1000 / refreshIntervalMs).toFixed(0)} frames a second)`);
    expect({ width: facts.width, height: facts.height }).toEqual(VIEWPORT);
  } finally {
    await host.close();
  }
});
