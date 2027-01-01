// TC-247 (task #219, architecture §3.4 "What `S_shell` and `S_settle` are made of"; NFR-PRF-01, US-35): the page's
// points are where they say. The built bundle (crates/serat-app/webview) runs in Chromium against a mocked backend
// that records its calls. A correctness check, not a budget; it says nothing of WebKitGTK or WebView2.
//
// The delays are put in from outside, without touching the bundle: into a module by a call Vue's runtime makes while
// it is evaluated (`createElement("template")`), into `mount` by the call that makes the editor's shadow root, and
// into the root listing by the mock, sent after the paint call.
//
// The delay tests replace the page's clock: each reading is 0.001 ms after the last, and a delay moves it on. So a
// part holds its delay and nothing of the machine's speed. Wall times of two runs differed by more than the delay
// allows (5 of 20 failed at a 6x slower CPU). The order and call-count tests keep the real clock.
import { test, expect, type Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DIST = path.join(path.dirname(fileURLToPath(import.meta.url)), "../../../crates/serat-app/webview");
const ORIGIN = "http://serat.test";
const DELAY_MS = 200;
/** What the stepped clock's own readings may add to a part. */
const SLACK_MS = 1;

/** The calls before `mark_first_paint` on `main` (85a85b4) with this mock: none may be added. */
const CALLS_BEFORE_PAINT_ON_MAIN: Record<string, number> = {
  backlinks: 1,
  get_ui_settings: 1,
  index_status: 1,
  mark_tree: 2,
  note_opened: 1,
  open_tree: 1,
  "plugin:event|listen": 12,
  read_file: 1,
};

type Delay = "none" | "module" | "mount" | "listing";

interface Seen {
  calls: { command: string; args: any }[];
  treeAsked: number;
  rootSent: number;
  delayed: boolean;
}

/** Runs in the page before the bundle. */
function mock({ delay, delayMs, stepped, note }: { delay: Delay; delayMs: number; stepped: boolean; note: string }): void {
  const w = window as any;
  let clock = 100;
  if (stepped) performance.now = () => (clock += 0.001);
  let sendLate: (() => void) | undefined;
  const seen: Seen = { calls: [], treeAsked: 0, rootSent: 0, delayed: false };
  w.__seen = seen;
  const busy = () => {
    if (seen.delayed) return;
    seen.delayed = true;
    clock += delayMs; // the delay under test
  };
  if (delay === "module") {
    const create = document.createElement.bind(document);
    document.createElement = ((tag: string, options?: ElementCreationOptions) => {
      if (tag === "template") busy();
      return create(tag, options);
    }) as typeof document.createElement;
  }
  if (delay === "mount") {
    const attach = Element.prototype.attachShadow;
    Element.prototype.attachShadow = function (this: Element, init: ShadowRootInit) {
      busy();
      return attach.call(this, init);
    };
  }
  w.__SERAT_BOOT__ = { vault: "/demo/vault", vault_id: "v1", open: "Note.md", settings_problems: [] };
  const answers: Record<string, unknown> = {
    index_status: { vault_id: "v1", state: { kind: "ready", note_count: 1 } },
    read_file: { path: "Note.md", hash: "h0", text: note },
    mark_first_paint: 12.5,
    mark_vault_usable: 20,
    resolve_links: [],
  };
  let id = 0;
  w.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback: () => ++id,
    unregisterCallback() {},
    convertFileSrc: (file: string) => file,
    invoke: async (command: string, args: any) => {
      // Copied: the channel and other objects of the page are not sent back to the test.
      seen.calls.push({ command, args: command === "open_tree" ? null : JSON.parse(JSON.stringify(args ?? null)) });
      if (command === "plugin:event|listen") return ++id;
      if (command === "open_tree") {
        seen.treeAsked = performance.now();
        const send = () => {
          seen.rootSent = performance.now();
          args.onMessage.onmessage({ kind: "listing", dir: "", entries: [{ name: "Note.md", kind: "note", sidecar: false }] });
          args.onMessage.onmessage({ kind: "complete", entries: 1, source: "walk" });
        };
        if (delay === "listing") sendLate = send;
        else setTimeout(send, 0);
        return null;
      }
      if (command === "mark_first_paint" && delay === "listing") {
        setTimeout(() => {
          seen.delayed = true;
          clock += delayMs; // the delay under test
          sendLate?.();
        }, 0);
      }
      return command in answers ? answers[command] : null;
    },
  };
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
}

async function start(page: Page, delay: Delay, stepped = false, note = "# Note\n"): Promise<Seen> {
  await page.route(`${ORIGIN}/**`, (route) => {
    const file = path.join(DIST, decodeURIComponent(new URL(route.request().url()).pathname));
    return route.fulfill({ path: fs.existsSync(file) && fs.statSync(file).isFile() ? file : path.join(DIST, "index.html") });
  });
  await page.addInitScript(mock, { delay, delayMs: DELAY_MS, stepped, note });
  await page.goto(`${ORIGIN}/index.html`);
  await page.waitForFunction(() => {
    const calls = (window as any).__seen.calls as Seen["calls"];
    const made = (command: string) => calls.some((c) => c.command === command);
    return made("mark_first_paint") && made("mark_vault_usable") && calls.some((c) => c.command === "mark_tree");
  });
  return page.evaluate(() => (window as any).__seen as Seen);
}

const paintArgs = (seen: Seen) => seen.calls.find((c) => c.command === "mark_first_paint")!.args;
const treeArgs = (seen: Seen) => seen.calls.find((c) => c.command === "mark_tree" && c.args.args.mark === "first_screen")!.args.args;

/** The parts the page's own values and the mock's two times give. */
function parts(seen: Seen): Record<string, number> {
  const paint = paintArgs(seen);
  const tree = treeArgs(seen);
  return {
    evaluate: paint.modulesRunMs - paint.entryRunMs,
    mount: paint.mountedMs - paint.modulesRunMs,
    frame: paint.frame1Ms - paint.mountedMs,
    paint: paint.frame2Ms - paint.frame1Ms,
    evidence: paint.paintSentMs - paint.frame2Ms,
    // The mock answers on the page's own thread, so it cannot answer before `mount` has returned (Rust can): its
    // time counts from then.
    rootSent: seen.rootSent - Math.max(seen.treeAsked, paint.mountedMs),
    rootApplied: tree.root_applied_ms - seen.rootSent,
    treeSent: tree.sent_ms - tree.root_applied_ms,
  };
}

/** How often each command was called before the paint. */
function beforePaint({ calls }: Seen): Record<string, number> {
  const made: Record<string, number> = {};
  for (const { command } of calls.slice(0, calls.findIndex((c) => c.command === "mark_first_paint"))) {
    made[command] = (made[command] ?? 0) + 1;
  }
  return made;
}

/** Fewer is timing (a call that came after the paint); more, or another command, is a new call. */
function noMoreThan(seen: Seen, allowed: Record<string, number>): void {
  for (const [command, count] of Object.entries(beforePaint(seen))) {
    expect(count, `${command} before the paint`).toBeLessThanOrEqual(allowed[command] ?? 0);
  }
}

test("no more calls before the paint than on main", async ({ page }) => {
  noMoreThan(await start(page, "none"), CALLS_BEFORE_PAINT_ON_MAIN);
});

// A table that holds a link is drawn with the first frame, and asks where its links lead: one call more than `main`
// makes, and no more. With links in the table only, that is one; with links in the text too, `main`'s one and this.
// The page often gathers both into one call, and a call may fall after the paint, so each case only has a limit.
const TABLE = "| to | and |\\n| --- | --- |\\n| [[One]] | [[Two]] |\\n| [[Three]] | [[One]] |";
for (const [where, note, limit] of [
  ["a table", `# Note\\n\\n${TABLE}\\n\\nText.\\n`, 1],
  ["a table and in the text", `# Note\\n\\nSee [[Four]].\\n\\n${TABLE}\\n`, 2],
] as const) {
  test(`a note with links in ${where} asks for them at most ${limit === 1 ? "once" : "twice"} before the paint`, async ({ page }) => {
    const seen = await start(page, "none", false, note);
    noMoreThan(seen, { ...CALLS_BEFORE_PAINT_ON_MAIN, resolve_links: limit });
    // The case can see the call: without this, a note that stopped asking would pass unnoticed.
    await expect.poll(() => page.evaluate(() => (window as any).__seen.calls.filter((c: any) => c.command === "resolve_links").length)).toBeGreaterThan(0);
    console.log(`resolve_links before the paint, links in ${where}: ${beforePaint(seen).resolve_links ?? 0}`);
  });
}

test("the points are there, in order, in the two calls that already exist", async ({ page }) => {
  const seen = await start(page, "none");
  const paint = paintArgs(seen);
  const order = ["entryRunMs", "modulesRunMs", "mountedMs", "frame1Ms", "frame2Ms", "paintSentMs"].map((k) => paint[k]);
  expect(order.every((v) => typeof v === "number" && v > 0), JSON.stringify(paint)).toBe(true);
  expect(order).toEqual([...order].sort((a, b) => a - b));
  expect(paint.timeOriginMs).toBeGreaterThan(1_000_000_000_000);
  const tree = treeArgs(seen);
  expect(tree.root_applied_ms).toBeGreaterThanOrEqual(seen.rootSent);
  expect(tree.sent_ms).toBeGreaterThanOrEqual(tree.root_applied_ms);
});

for (const [delay, own] of [["module", "evaluate"], ["mount", "mount"], ["listing", "rootSent"]] as const) {
  test(`a delay of ${DELAY_MS} ms in the ${delay} shows in its own part only`, async ({ browser }) => {
    const run = async (which: Delay) => {
      const context = await browser.newContext();
      try {
        return await start(await context.newPage(), which, true);
      } finally {
        await context.close();
      }
    };
    const plain = parts(await run("none"));
    const seen = await run(delay);
    expect(seen.delayed, "the delay was put in").toBe(true);
    const slowed = parts(seen);
    const report = JSON.stringify({ plain, slowed });
    expect(slowed[own], report).toBeGreaterThanOrEqual(DELAY_MS);
    expect(Math.abs(slowed[own] - plain[own] - DELAY_MS), report).toBeLessThanOrEqual(SLACK_MS);
    for (const part of Object.keys(plain).filter((p) => p !== own)) {
      expect(Math.abs(slowed[part] - plain[part]), `${part}: ${report}`).toBeLessThanOrEqual(SLACK_MS);
    }
    if (delay === "listing") {
      const commands = seen.calls.map((c) => c.command);
      expect(commands.indexOf("mark_first_paint"), "the listing arrived after the paint").toBeLessThan(commands.indexOf("mark_tree"));
      expect(treeArgs(seen).root_applied_ms).toBeGreaterThan(paintArgs(seen).paintSentMs);
    }
  });
}
