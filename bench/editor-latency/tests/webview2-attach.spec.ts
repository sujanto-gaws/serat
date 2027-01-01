// How the harness reaches WebView2, and what it reaches (task #480; NFR-PRF-02, NFR-PRF-08).
// Playwright project "attach", Windows with SERAT_WEBVIEW2_HOST only. No timing is judged here.
//
// The first test is the way the harness attaches, and must pass. The second reports, and asserts
// nothing, what WebView2's own variable WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS does: the shipped
// app can be given a port only that way.
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { test, expect } from "@playwright/test";
import { WEBVIEW2_HOST, startHost, freePort, VIEWPORT } from "./webview2";

/** wry's default arguments (wry 0.55.1, `create_environment`), which Serat's window runs with. */
const WRY_DEFAULT = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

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

const answers = (port: number) =>
  new Promise<string>((resolve) => {
    const request = http.get({ host: "127.0.0.1", port, path: "/json/version", timeout: 2_000 }, (response) => {
      let body = "";
      response.on("data", (d) => (body += d));
      response.on("end", () => resolve(body.replace(/\s+/g, " ").slice(0, 200)));
    });
    request.on("error", (e) => resolve(`no: ${e.message}`));
    request.on("timeout", () => request.destroy(new Error("timeout")));
  });

function activePortFiles(folder: string): string {
  const found = [folder, path.join(folder, "EBWebView")]
    .map((d) => path.join(d, "DevToolsActivePort"))
    .filter((f) => fs.existsSync(f))
    .map((f) => `${f}: ${fs.readFileSync(f, "utf8").replace(/\s+/g, " ")}`);
  return found.length ? found.join("; ") : "none";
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
    const wryKept = ours.some((p) => p.commandLine.includes(WRY_DEFAULT));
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
    expect({ width: facts.width, height: facts.height }).toEqual(VIEWPORT);
  } finally {
    await host.close();
  }
});

/** One start of the host with the port NOT passed by the program: what arrived, and who answered. */
async function probe(name: string, how: { dataFolder: boolean; elevated: "as the job" | "restricted" }): Promise<void> {
  const port = await freePort();
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "serat-probe-"));
  const folder = path.join(temp, "data");
  fs.mkdirSync(folder);
  const variables: Record<string, string> = { WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` };
  if (how.dataFolder) variables.WEBVIEW2_USER_DATA_FOLDER = folder;
  const errors = path.join(temp, "stderr.txt");
  const before = new Set(webviewProcesses().map((p) => p.id));
  let exit = () => "not ours to see (started through runas)";
  let stop = async () => {};
  if (how.elevated === "as the job") {
    const child = spawn(WEBVIEW2_HOST!, [], { stdio: ["pipe", "ignore", fs.openSync(errors, "w")], env: { ...process.env, ...variables } });
    exit = () => (child.exitCode === null ? "still running" : `exited with ${child.exitCode}`);
    stop = async () => {
      child.stdin?.end();
      await new Promise((r) => setTimeout(r, 3_000));
      if (child.exitCode === null) child.kill();
    };
  } else {
    // `runas /trustlevel:0x20000` starts a program with the administrator rights taken away. `ping` holds the
    // host's standard input open for about half a minute, after which the host ends by itself.
    const script = path.join(temp, "start.cmd");
    fs.writeFileSync(script, [
      "@echo off",
      ...Object.entries(variables).map(([k, v]) => `set "${k}=${v}"`),
      `net session >nul 2>&1 && (echo elevated> "${path.join(temp, "rights.txt")}") || (echo not elevated> "${path.join(temp, "rights.txt")}")`,
      `ping -n 30 127.0.0.1 | "${path.resolve(WEBVIEW2_HOST!)}" 2> "${errors}"`,
    ].join("\r\n"));
    const started = spawn("runas.exe", ["/trustlevel:0x20000", `cmd.exe /c ${script}`], { stdio: "inherit" });
    await new Promise((r) => started.once("exit", r));
    stop = async () => { await new Promise((r) => setTimeout(r, 20_000)); };
  }
  await new Promise((r) => setTimeout(r, 10_000));
  const reply = await answers(port);
  const processes = webviewProcesses().filter((p) => !before.has(p.id));
  const read = (f: string) => (fs.existsSync(f) ? fs.readFileSync(f, "utf8").trim() : "nothing");
  console.log(`--- ${name} ---`);
  console.log(`port ${port}; /json/version: ${reply}`);
  console.log(`host: ${exit()}; rights: ${how.elevated === "restricted" ? read(path.join(temp, "rights.txt")) : "as the job"}; stderr: ${read(errors)}`);
  console.log(`DevToolsActivePort: ${activePortFiles(folder)}`);
  console.log(`msedgewebview2 processes that were not there before: ${processes.length}; running before: ${before.size}`);
  for (const p of processes) console.log(`  pid ${p.id} parent ${p.parent}: ${p.commandLine}`);
  await stop();
}

test("report only: what WebView2's own variable does", async () => {
  test.skip(!WEBVIEW2_HOST, "SERAT_WEBVIEW2_HOST is not set");
  // The command lines name folders of the account, so this runs on a hosted runner only.
  test.skip(!process.env.CI, "reports full command lines; hosted runners only");
  test.setTimeout(180_000);
  const elevated = powershell("([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)");
  console.log(`this job runs elevated: ${elevated}`);
  await probe("variable, its own data folder, rights of the job", { dataFolder: true, elevated: "as the job" });
  await probe("variable, no data folder given, rights of the job", { dataFolder: false, elevated: "as the job" });
  await probe("variable, its own data folder, without administrator rights", { dataFolder: true, elevated: "restricted" });
});
