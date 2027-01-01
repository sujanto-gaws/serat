// Where the page under test runs (task #480; NFR-PRF-02, NFR-PRF-08, ADR-0019).
//
// The specs take `test` from here. With SERAT_WEBVIEW2_HOST unset it IS Playwright's `test`,
// and nothing changes. With it set to the built `webview2-host` program (bench/webview2-host),
// every page is a real WebView2 window of that program, driven over the DevTools protocol.
// Scenarios, sample counts, controls and rules are the specs' own and are the same.
//
// How it attaches: the host is given a port (`SERAT_WEBVIEW2_PORT`) and passes
// `--remote-debugging-port` to WebView2 itself, beside wry's default arguments, and a new,
// empty data folder (`SERAT_WEBVIEW2_DATA`). The loader's own variable, given from outside,
// opens no port (README, *In a WebView2 window*). The port is on 127.0.0.1 only and lives as
// long as one test.
//
// One host process per document: a WebView2 window has no second tab to open, so
// `context.newPage()` starts another host, and `page.close()` on it ends that host.
import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { test as base, expect, chromium, type Browser, type BrowserContext, type Page } from "@playwright/test";

export const WEBVIEW2_HOST = process.env.SERAT_WEBVIEW2_HOST;
/** The Chromium runs' viewport (`devices["Desktop Chrome"]`); the host window asks for the same. */
export const VIEWPORT = { width: 1280, height: 720 };

export interface Host {
  browser: Browser;
  page: Page;
  port: number;
  /** What the host has written to its standard error. */
  said: () => string;
  close: () => Promise<void>;
}

export function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address() as net.AddressInfo;
      server.close(() => resolve(port));
    });
  });
}

export async function startHost(exe: string): Promise<Host> {
  if (!fs.existsSync(exe)) throw new Error(`no WebView2 host at SERAT_WEBVIEW2_HOST. Build it: cargo build --release -p webview2-host`);
  const port = await freePort();
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "serat-webview2-"));
  const child = spawn(exe, [], {
    stdio: ["pipe", "inherit", "pipe"],
    env: { ...process.env, SERAT_WEBVIEW2_PORT: String(port), SERAT_WEBVIEW2_DATA: profile },
  });
  let said = "";
  child.stderr!.on("data", (d) => { said += String(d); });
  const ended = new Promise<void>((resolve) => child.once("exit", () => resolve()));
  const stop = async () => {
    child.stdin?.end();
    const timer = setTimeout(() => child.kill(), 5_000);
    await ended;
    clearTimeout(timer);
    // The browser processes let go of the profile a moment after the host has gone.
    try {
      fs.rmSync(profile, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
    } catch {
      // Left in the temporary folder.
    }
  };
  let last = "";
  const until = Date.now() + 30_000;
  while (Date.now() < until) {
    if (child.exitCode !== null) throw new Error(`the WebView2 host exited with ${child.exitCode} before it could be attached to: ${said.trim()}`);
    try {
      const browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`, { timeout: 5_000 });
      const page = browser.contexts()[0]?.pages()[0];
      if (page) {
        // The host's own document. Before it, the window is still navigating and an evaluation
        // there is lost ("Execution context was destroyed").
        await page.waitForFunction(() => document.title === "serat-bench-host" && document.readyState === "complete", null, { timeout: 15_000 });
        return {
          said: () => said,
          browser,
          page,
          port,
          close: async () => {
            await browser.close().catch(() => {});
            await stop();
          },
        };
      }
      await browser.close();
      last = "no page yet";
    } catch (e) {
      last = String(e);
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  await stop();
  throw new Error(`could not attach to the WebView2 host over the DevTools protocol within 30 s: ${last}; host exit code ${child.exitCode}; host said: ${said.trim() || "nothing"}`);
}

/** The window must show the viewport the scenarios were written for; a screen too small or scaled so that
 * Windows shrinks the window would measure something else. */
export async function assertViewport({ page, said }: Host): Promise<void> {
  await page
    .waitForFunction((v) => window.innerWidth === v.width && window.innerHeight === v.height, VIEWPORT, { timeout: 10_000 })
    .catch(() => undefined); // the comparison below says what it is instead
  const size = await page.evaluate(() => ({ width: window.innerWidth, height: window.innerHeight }));
  expect(size, `the WebView2 window's viewport (use a screen on which a 1280x720 window fits); ${said().trim()}`).toEqual(VIEWPORT);
}

const webview2Test = base.extend({
  // Only `version()` is asked of `browser` by the specs (the header of each run). No window is left open
  // for it: a second window on top of the measured one would cover it.
  browser: [
    async ({}, use) => {
      const host = await startHost(WEBVIEW2_HOST!);
      const version = host.browser.version();
      await host.close();
      await use({ version: () => version } as unknown as Browser);
    },
    { scope: "worker" },
  ],
  context: async ({}, use) => {
    const hosts: Host[] = [];
    const open = async (): Promise<Page> => {
      const host = await startHost(WEBVIEW2_HOST!);
      hosts.push(host);
      await assertViewport(host);
      host.page.close = () => host.close();
      return host.page;
    };
    let first: Page | undefined;
    // A context of its own kind: `newPage` is a new window, and no window is opened until one is asked for.
    const context = {
      newPage: async () => {
        const page = await open();
        first ??= page;
        return page;
      },
      browser: () => hosts[0]?.browser ?? null,
    };
    await use(context as unknown as BrowserContext);
    for (const host of hosts.reverse()) await host.close().catch(() => {});
  },
  page: async ({ context }, use) => {
    await use(await context.newPage());
  },
});

export const test: typeof base = WEBVIEW2_HOST ? webview2Test : base;
export { expect };
