// How the harness reaches WebView2, and what it reaches (task #480; NFR-PRF-02, NFR-PRF-08).
// Playwright project "attach", Windows with SERAT_WEBVIEW2_HOST only. No timing is judged here.
import { execFileSync } from "node:child_process";
import { test, expect } from "@playwright/test";
import { WEBVIEW2_HOST, assertViewport, startHost } from "./webview2";

/** wry's default arguments (wry 0.55.1, `create_environment`), which Serat's window runs with. */
const WRY_DEFAULT = ["--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection", "--autoplay-policy=no-user-gesture-required"];

const powershell = (script: string) =>
  execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }).trim();

interface WebViewProcess { id: number; parent: number; commandLine: string }

function webviewProcesses(): WebViewProcess[] {
  const text = powershell(
    "@(Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | " +
      "ForEach-Object { @{ id = $_.ProcessId; parent = $_.ParentProcessId; commandLine = \"$($_.CommandLine)\" } }) | ConvertTo-Json -Compress",
  );
  return text ? ([] as WebViewProcess[]).concat(JSON.parse(text)) : [];
}

test("the bare window is attached to through an argument the host passes with wry's own", async () => {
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
    const ours = webviewProcesses().filter((p) => p.commandLine.includes(`--remote-debugging-port=${host.port}`) && !p.commandLine.includes("--type="));
    const wryKept = ours.some((p) => WRY_DEFAULT.every((argument) => p.commandLine.includes(argument)));
    console.log(`WebView2 ${host.browser.version()}: viewport ${facts.width}x${facts.height}, scale ${facts.scale}, screen ${facts.screen}, ${facts.visibility}; ` +
      `browser processes with the port: ${ours.length}, with wry's default arguments: ${wryKept}`);
    expect(wryKept, "the window runs with wry's default arguments as well as the port").toBe(true);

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
    await assertViewport(host);
  } finally {
    await host.close();
  }
});
