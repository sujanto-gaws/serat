// NFR-PRF-02 budget job, the real-IPC arm (task #61, rule E0, see measure.ts).
// Serves NFR-PRF-02, FR-EDT-01, FR-VLT-03, US-35, C-06, architecture.md 9.3 "the stub answers with latencies
// recorded from the real binary".
//
// Playwright project "real-ipc" (depends on "controls"). The same keystrokes, the same caret place and the same
// scoring as the subject, in two arms on the same run:
//
//   stub   the IPC client answers instantly (as in the subject spec); `save_patch` returns a plausible FileWritten
//   real   every IPC command is forwarded over loopback to a REAL serat-app `AppState` with a real vault open
//          (crates/serat-app/examples/editor_ipc_bridge.rs): `save_patch` patches the note's byte range and submits
//          it to the index writer, `note_opened` registers the buffer, `read_file` reads.
//
// Typing is in bursts (25 keys, then a pause that puts the debounced save, 1 s idle, at the start of the next
// burst) so that the save round trip, and the index work it starts, land INSIDE the measured keys. After each run
// the harness asserts the real saves landed: the note on disk is the fixture plus exactly the typed characters.
//
// WHAT THIS ARM DOES NOT INCLUDE: Tauri's own transport between the webview and the Rust process. The bridge is
// a separate process on loopback; WebView2's message channel and the custom-protocol serialisation are not in
// the figure. Rust work is off the renderer's main thread, as in the application. The bridge also prints
// per-command p50/p95/max measured inside it, which is the table the plan asks the stub to replay.
//
// Needs the bridge binary: `cargo build --example editor_ipc_bridge -p serat-app` (path in SERAT_IPC_BRIDGE, or
// $CARGO_TARGET_DIR/debug/examples/editor_ipc_bridge). Without it the real arm fails loudly with that command.
// REPORT ONLY, like the scenarios.
import { test, expect } from "./webview2";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { installCapture, judge, runKeystrokes, percentOnTime, p95FramesToPaint, latencyDiagnostic, type Cadence } from "./measure";
import { SUBJECT_MIN_ON_TIME, SUBJECT_KEYS } from "./arms";
import { openNoteForLatencyTest, buildFixtureNote, benchDistDir } from "./subject";
import { goToLine, placeOnLine, findLine } from "./caret";
import { ENGINE, RULE_STATEMENT, fmt, pct } from "./report";

const SUBJECT_LABEL = process.env.SERAT_SUBJECT_LABEL ?? "unlabelled build";
const TEXT = buildFixtureNote();
const LINES = TEXT.split("\n");
const NOTE = "bench.md";
/** 25 keys, then 950 ms more: the 1 s autosave fires about 50 ms before the next burst's first key. */
const BURST = { every: 25, ms: 950 };

test.beforeAll(async ({ browser }) => { console.log(RULE_STATEMENT(browser.version())); });

function bridgePath(): string {
  const target = process.env.CARGO_TARGET_DIR ?? path.resolve(path.dirname(new URL(import.meta.url).pathname), "../../../target");
  return process.env.SERAT_IPC_BRIDGE ?? path.join(target, "debug", "examples", "editor_ipc_bridge");
}

interface Bridge { url: string; token: string; vault: string; stop: () => Promise<void> }

async function startBridge(others: Record<string, string> = {}): Promise<Bridge> {
  const exe = bridgePath();
  if (!fs.existsSync(exe)) {
    throw new Error(`no IPC bridge at ${exe}. Build it: cargo build --example editor_ipc_bridge -p serat-app (or set SERAT_IPC_BRIDGE).`);
  }
  const vault = fs.mkdtempSync(path.join(os.tmpdir(), "serat-prf02-vault-"));
  fs.writeFileSync(path.join(vault, NOTE), TEXT);
  for (const [name, text] of Object.entries(others)) {
    fs.mkdirSync(path.dirname(path.join(vault, name)), { recursive: true });
    fs.writeFileSync(path.join(vault, name), text);
  }
  const child: ChildProcess = spawn(exe, [vault], { stdio: ["pipe", "pipe", "inherit"] });
  const ready = await new Promise<{ port: number; token: string }>((resolve, reject) => {
    let buf = "";
    const timer = setTimeout(() => reject(new Error("the IPC bridge did not print READY within 90 s")), 90_000);
    child.stdout!.on("data", (d) => {
      buf += String(d);
      const m = /READY (\d+) ([0-9a-f]+)/.exec(buf);
      if (m) { clearTimeout(timer); resolve({ port: Number(m[1]), token: m[2] }); }
    });
    child.once("exit", (code) => reject(new Error(`the IPC bridge exited early (${code})`)));
  });
  return {
    url: `http://127.0.0.1:${ready.port}`,
    token: ready.token,
    vault,
    stop: async () => {
      child.stdin!.end();
      await new Promise<void>((r) => { child.once("exit", () => r()); setTimeout(r, 3000); });
      fs.rmSync(vault, { recursive: true, force: true });
    },
  };
}

async function invoke<T>(bridge: Bridge, command: string, args: unknown): Promise<T> {
  const r = await fetch(`${bridge.url}/invoke/${command}`, { method: "POST", headers: { "content-type": "application/json", "x-serat-bridge-token": bridge.token }, body: JSON.stringify({ args }) });
  const v = (await r.json()) as { __error?: unknown } & T;
  if (v && (v as { __error?: unknown }).__error) throw new Error(`${command}: ${JSON.stringify((v as { __error: unknown }).__error)}`);
  return v;
}

const cadences: [string, Cadence][] = [["strict", { kind: "strict" }], ["swept", { kind: "swept", seed: 1 }]];

for (const arm of ["stub", "real"] as const) {
  test(`NFR-PRF-02 real-IPC [${arm}]: typing mid-note in bursts, saves landing inside the measured keys; >= 95% in the first frame`, async ({ page }) => {
    test.setTimeout(900_000);
    const bridge = arm === "real" ? await startBridge() : null;
    try {
      const chromiumVersion = page.context().browser()?.version();
      const rows: string[] = [];
      const verdicts: string[] = [];
      const rs: number[] = [];
      let worst = 1;
      let opened = false;
      for (const [label, cadence] of cadences) {
        let note: { path: string; hash: string } | undefined;
        if (bridge) {
          // Fresh note on disk for every cadence; the previous page's buffer is closed first.
          if (opened) await invoke(bridge, "note_closed", { path: NOTE, base_hash: "" }).catch(() => undefined);
          fs.writeFileSync(path.join(bridge.vault, NOTE), TEXT);
          await new Promise((r) => setTimeout(r, 1500)); // let the watcher and the index settle on the rewrite
          const read = await invoke<{ hash: string; text: string }>(bridge, "read_file", { path: NOTE });
          expect(read.text.length, "the vault holds the fixture").toBe(TEXT.length);
          note = { path: NOTE, hash: read.hash };
        }
        // One fresh document per cadence (the init scripts re-run on reload); the first cadence reuses the first load.
        const subject = await openNoteForLatencyTest(page, { text: TEXT, ipcBridge: bridge?.url, ipcToken: bridge?.token, note });
        opened = true;
        const { refreshIntervalMs } = await installCapture(page);
        rs.push(refreshIntervalMs);
        const at = findLine(LINES, 0.5, (l) => /^Paragraph \d+ links/.test(l));
        const n = /^Paragraph (\d+) /.exec(LINES[at])![1];
        const line = await goToLine(page, subject.editor, LINES, at, `Paragraph ${n} links`);
        await placeOnLine(page, subject.editor, line, `Paragraph ${n} links`, "end", LINES[at].length);
        await new Promise((r) => setTimeout(r, 600));
        const { scores, summary } = await runKeystrokes(page, subject.editor, SUBJECT_KEYS, { cadence, bar: SUBJECT_MIN_ON_TIME, burst: BURST });
        verdicts.push(summary.verdict);
        const on = percentOnTime(scores);
        worst = Math.min(worst, on);
        const d = latencyDiagnostic(scores);
        let ipcNote = "IPC answered instantly by the stub";
        if (bridge) {
          // The real saves must have landed: the note on disk is the fixture plus exactly the typed characters.
          // Content, not length: the fixture with exactly the typed characters inserted at the caret offset
          // (the end of the chosen paragraph line, in UTF-16 units as the editor counts them).
          const caretOffset = LINES.slice(0, at).reduce((n, l) => n + l.length + 1, 0) + LINES[at].length;
          const expected = TEXT.slice(0, caretOffset) + "x".repeat(SUBJECT_KEYS) + TEXT.slice(caretOffset);
          let onDisk = "";
          for (let i = 0; i < 30 && onDisk !== expected; i++) {
            await new Promise((r) => setTimeout(r, 200));
            onDisk = (await invoke<{ text: string }>(bridge, "read_file", { path: NOTE })).text;
          }
          expect(onDisk === expected, "the real save_patch calls left the note as the fixture with the typed characters inserted at the caret").toBe(true);
          const stats = (await (await fetch(`${bridge.url}/stats`, { headers: { "x-serat-bridge-token": bridge.token } })).json()) as Record<string, { count: number; p50_ms: number; p95_ms: number; max_ms: number }>;
          const sp = stats["save_patch"];
          expect(sp?.count ?? 0, "saves went through the bridge during the run").toBeGreaterThanOrEqual(10);
          ipcNote = `REAL serat-app over loopback; bridge-side ms per command: ${Object.entries(stats).filter(([c]) => !c.startsWith("save_patch.phase.")).map(([c, s]) => `${c} n=${s.count} p50=${s.p50_ms.toFixed(1)} p95=${s.p95_ms.toFixed(1)} max=${s.max_ms.toFixed(1)}`).join(", ")}`;
        }
        rows.push(`${label} (bursts ${BURST.every}+${BURST.ms} ms; ${ipcNote}): ${fmt(summary)}; ${pct(on)} on time, p95 frames=${p95FramesToPaint(scores)}, ${d.withEntry}/${SUBJECT_KEYS} with ET entry (mean ${d.meanMs.toFixed(1)} ms, max ${d.maxMs.toFixed(1)} ms)`);
        const dump = process.env.SERAT_DUMP_DIR;
        if (dump) {
          fs.mkdirSync(dump, { recursive: true });
          fs.writeFileSync(`${dump}/${SUBJECT_LABEL}-realipc-${arm}-${label}.json`, JSON.stringify({ build: SUBJECT_LABEL, chromium: chromiumVersion, arm, cadence: label, R: refreshIntervalMs, summary, scores }));
        }
        await subject.close();
      }
      console.log(`REAL-IPC ${SUBJECT_LABEL} [${arm}] report-only; n=${SUBJECT_KEYS} per cadence, R=${rs.map((r) => r.toFixed(2)).join("/")}, load average ${os.loadavg().map((x) => x.toFixed(1)).join("/")} on ${os.cpus().length} CPUs, ${ENGINE(chromiumVersion)}: ${rows.join(" | ")}`);
      judge(Math.min(...rs), () => {
        expect(verdicts, "every cadence must be PASS; INDETERMINATE is not a pass").toEqual(["PASS", "PASS"]);
        expect(worst).toBeGreaterThanOrEqual(SUBJECT_MIN_ON_TIME);
      });
    } finally {
      await bridge?.stop();
    }
  });
}

// TC-208, task #374 (NFR-PRF-02, FR-NAV-08; ADR-0016, ADR-0019): typing with no pause at all, so that a save lands
// inside the measured keys only if the editor saves while typing, each commit's `index://changed` handed to
// the page, and the backlinks pane reading a note with 679 inbound links ("open") or no note ("closed": the
// shell restores nothing, so the pane stays idle; P1 has no command that hides it).
// The restored note is also the one the type warning bar asks about (#370), and the other arms restore none, so
// "open" minus "closed" is the cost of the pane and of the warnings read together, not of the pane alone.
const INBOUND = 679;
/** A cadence types 500 keys for 50 s or more: about 25 saves at one every 2 s. Fewer than this and the
 * arm did not measure typing with saves. */
const MIN_SAVES = 15;
const LINKERS = Object.fromEntries(
  Array.from({ length: INBOUND }, (_, i) => [`link-${String(i).padStart(3, "0")}.md`, `# Note ${i}\n\nThis paragraph of note ${i} points at [[bench]] and says a little more about why.\n`]),
);

// The third arm, a query block on screen with no pane reading: each index change runs a visible block again.
const QUERY_ROWS = 100;
const ROWS = Object.fromEntries(
  Array.from({ length: QUERY_ROWS }, (_, i) => [`rows/row-${String(i).padStart(3, "0")}.md`, `---\nstatus: ${["todo", "doing", "done"][i % 3]}\ndue: 2026-${String((i % 12) + 1).padStart(2, "0")}-15\npriority: ${i % 7}\nowner: person-${i % 19}\n---\n\nRow ${i}.\n`]),
);
/** How much of the table must be inside the editor's pane at every frame of the typing: the header and three rows. */
const TABLE_MIN_VISIBLE_PX = 100;
/** Room the start position must leave below that: the typed line grows as the 500 keys wrap (252 px in headless
 * Chromium at 1280 x 720) and pushes the block down by as much. */
const TABLE_GROWTH_ROOM_PX = 300;
/** The line typed on; the query block follows it, so both are on screen and the typing is above the block. It is
 * scrolled to the top of the pane before the typing, or the growth pushes the table off the bottom. */
const TYPED_LINE = findLine(LINES, 0.5, (l) => /^Paragraph \d+ links/.test(l));
const QUERY_LINES = [...LINES.slice(0, TYPED_LINE + 1), "", "```sq", 'from folder:"rows" select status, due, priority, owner', "```", ...LINES.slice(TYPED_LINE + 1)];

/** What was measured, so that an old build cannot pass for a new one: the bench bundle, the bridge and the
 * commit of the checkout this spec runs from. */
function buildIdentity(): string {
  const dist = benchDistDir();
  const bundle = createHash("sha256");
  for (const name of (fs.readdirSync(dist, { recursive: true }) as string[]).sort()) {
    const file = path.join(dist, name);
    if (fs.statSync(file).isFile()) bundle.update(name.replaceAll("\\", "/")).update("\0").update(fs.readFileSync(file));
  }
  const bridge = createHash("sha256").update(fs.readFileSync(bridgePath())).digest("hex");
  const here = path.dirname(new URL(import.meta.url).pathname);
  // A checkout git cannot read must not stop the run before its figures are printed.
  const git = (...args: string[]) => {
    try {
      return execFileSync("git", ["-C", here, ...args], { encoding: "utf8" }).trim();
    } catch {
      return "unknown";
    }
  };
  const changed = git("status", "--porcelain", "--untracked-files=no") ? " with uncommitted changes" : "";
  return `bench bundle sha256=${bundle.digest("hex")}, bridge sha256=${bridge}, checkout=${git("rev-parse", "HEAD")}${changed}`;
}

for (const [arm, title] of [["open", "backlinks pane open"], ["closed", "backlinks pane closed"], ["query", "a query block of 100 rows on screen"]] as const) {
  test(`TC-208 NFR-PRF-02 real-IPC saves while typing, ${title}: >= 95% in the first frame`, async ({ page }) => {
    test.setTimeout(900_000);
    const pane = arm === "open" ? "open" : "closed";
    const lines = arm === "query" ? QUERY_LINES : LINES;
    const text = lines.join("\n");
    const bridge = await startBridge(arm === "query" ? ROWS : LINKERS);
    let figures = "";
    try {
      const rows: string[] = [];
      const verdicts: string[] = [];
      const saved: number[] = [];
      const reruns: { events: number; answered: number; warnings: number }[] = [];
      const readsSeen: number[] = [];
      let tableNote = "";
      let worst = 1;
      let opened = false;
      const screens: number[] = [];
      for (const [label, cadence] of cadences) {
        if (opened) await invoke(bridge, "note_closed", { path: NOTE, base_hash: "" }).catch(() => undefined);
        fs.writeFileSync(path.join(bridge.vault, NOTE), text);
        await new Promise((r) => setTimeout(r, 1500));
        const loadBefore = os.loadavg()[0];
        const read = await invoke<{ hash: string; text: string }>(bridge, "read_file", { path: NOTE });
        const stats = async () => (await (await fetch(`${bridge.url}/stats`, { headers: { "x-serat-bridge-token": bridge.token } })).json()) as Record<string, { count: number; p95_ms: number }>;
        const subject = await openNoteForLatencyTest(page, { text, ipcBridge: bridge.url, ipcToken: bridge.token, note: { path: NOTE, hash: read.hash }, bootOpen: pane === "open" ? NOTE : undefined });
        opened = true;
        if (pane === "open") await expect(page.locator(".pane-context")).toContainText(String(INBOUND), { timeout: 30_000 });
        // What the application does by itself: hand each index://changed to the page.
        await page.evaluate(({ url, token }) => {
          const w = window as any;
          w.__events = 0;
          w.__eventsError = null;
          void (async () => {
            for (;;) {
              const generations: number[] = await (await fetch(`${url}/events`, { headers: { "x-serat-bridge-token": token } })).json();
              for (const generation of generations) {
                w.__events++;
                w.__SERAT_STUB_EMIT__("index://changed", { vault_id: w.__SERAT_BOOT__.vault_id, generation });
              }
            }
          })().catch((error) => (w.__eventsError = String(error)));
        }, { url: bridge.url, token: bridge.token });
        const { refreshIntervalMs: R } = await installCapture(page);
        screens.push(R);
        const at = TYPED_LINE;
        const n = /^Paragraph (\d+) /.exec(lines[at])![1];
        const line = await goToLine(page, subject.editor, lines, at, `Paragraph ${n} links`);
        await placeOnLine(page, subject.editor, line, `Paragraph ${n} links`, "end", lines[at].length);
        if (arm === "query") {
          const table = page.locator(`[data-testid="serat-editor"] .serat-query table[aria-rowcount="${QUERY_ROWS + 1}"]`);
          await expect(table, "the query block shows its rows, on screen").toBeInViewport({ timeout: 30_000 });
          // The typed line to the top of the pane, inside the editor's 24 px scroll margin.
          await page.locator('[data-testid="serat-editor"] .cm-scroller').evaluate((s, text) => {
            const typed = [...(s.getRootNode() as ShadowRoot).querySelectorAll(".cm-line")].find((l) => l.textContent === text)!;
            s.scrollTop += typed.getBoundingClientRect().top - s.getBoundingClientRect().top - 24;
          }, lines[at]);
        }
        await new Promise((r) => setTimeout(r, 600));
        if (arm === "query") {
          // An IntersectionObserver, not a measurement per key: it forces no layout inside the measured keys, and it
          // reports at every rendered frame in which the visible part crosses a step, so between the keys as well. It
          // sees clipping by the pane and the window, not something else drawn over the table.
          const room = await page.locator(`[data-testid="serat-editor"] .serat-query table[aria-rowcount="${QUERY_ROWS + 1}"]`).evaluate((table, min) => new Promise<number>((resolve) => {
            const w = window as any;
            const seen = (w.__tableSeen = { min: Infinity, last: 0, reports: 0 });
            const record = (entries: IntersectionObserverEntry[]) => {
              for (const e of entries) {
                seen.last = e.isIntersecting ? e.intersectionRect.height : 0;
                seen.min = Math.min(seen.min, seen.last);
                seen.reports++;
              }
            };
            const steps = Array.from({ length: 1001 }, (_, i) => i / 1000);
            const threshold = [...steps, Math.min(1, min / table.getBoundingClientRect().height)].sort((a, b) => a - b);
            const observer = new IntersectionObserver((entries) => { record(entries); resolve(seen.last); }, { threshold });
            w.__tableStop = () => { record(observer.takeRecords()); observer.disconnect(); return seen; };
            observer.observe(table);
          }), TABLE_MIN_VISIBLE_PX);
          expect.soft(room, "the start position leaves room for the typed line to grow above the table, px of table visible").toBeGreaterThanOrEqual(TABLE_MIN_VISIBLE_PX + TABLE_GROWTH_ROOM_PX);
        }
        const before = await stats();
        const eventsBefore = await page.evaluate(() => (window as any).__events as number);
        const framesBefore = await page.evaluate(() => (window as any).__seratCapture.frames.length as number);
        const { scores, summary } = await runKeystrokes(page, subject.editor, SUBJECT_KEYS, { cadence, bar: SUBJECT_MIN_ON_TIME });
        const after = await stats();
        const events = (await page.evaluate(() => (window as any).__events as number)) - eventsBefore;
        const longFrames = await page.evaluate(({ from, r }) => {
          const f: number[] = (window as any).__seratCapture.frames.slice(from);
          const gaps = f.slice(1).map((t, i) => t - f[i]);
          return { over: gaps.filter((g) => g > 1.5 * r).length, of: gaps.length, max: Math.max(...gaps) };
        }, { from: framesBefore, r: R });
        const count = (c: string) => (after[c]?.count ?? 0) - (before[c]?.count ?? 0);
        const refused = count("save_patch.refused");
        const saves = count("save_patch") - refused;
        saved.push(saves);
        const refusedQueries = count("query.refused");
        expect.soft(await page.evaluate(() => (window as any).__eventsError as string | null), "the delivery of index://changed to the page").toBeNull();
        const refusedReads = count("backlinks.refused");
        const reads = count("backlinks") - refusedReads;
        readsSeen.push(count("backlinks"));
        const refusedWarnings = count("note_warnings.refused");
        const warnings = count("note_warnings") - refusedWarnings;
        reruns.push({ events, answered: arm === "open" ? reads : count("query") - refusedQueries, warnings });
        if (pane === "open") await expect.soft(page.locator(".pane-context"), "the pane still shows the whole list").toContainText(String(INBOUND));
        // Soft, as every check here: a failure still fails the test, after the figures line is printed.
        if (arm === "query") {
          const seen = await page.evaluate(() => (window as any).__tableStop() as { min: number; last: number; reports: number });
          expect.soft(seen.min, "the least of the table visible at any frame of the typing, px").toBeGreaterThanOrEqual(TABLE_MIN_VISIBLE_PX);
          tableNote = `, table visible at least ${seen.min.toFixed(0)} px`;
        }
        // Everything typed must end up on disk, where it was typed.
        const caret = lines.slice(0, at).reduce((sum, l) => sum + l.length + 1, 0) + lines[at].length;
        const expected = text.slice(0, caret) + "x".repeat(SUBJECT_KEYS) + text.slice(caret);
        await expect.configure({ soft: true }).poll(async () => (await invoke<{ text: string }>(bridge, "read_file", { path: NOTE })).text === expected, { message: "the note on disk holds the typed text", timeout: 15_000 }).toBe(true);
        if (saves > 1) expect.soft(events, "the saves' index://changed reached the page").toBeGreaterThan(0);
        verdicts.push(summary.verdict);
        const on = percentOnTime(scores);
        worst = Math.min(worst, on);
        rows.push(`${label}: saves=${saves}, refused=${refused}, events=${events}, backlinks reads=${reads}, refused reads=${refusedReads}, warnings reads=${warnings}, refused warnings reads=${refusedWarnings}, query runs=${count("query") - refusedQueries}, refused queries=${refusedQueries}${tableNote}, load ${loadBefore.toFixed(1)} to ${os.loadavg()[0].toFixed(1)}; keys over budget ${scores.filter((s) => s.framesToPaint > 1).length}/${SUBJECT_KEYS} (${pct(on)} on time, p95 frames=${p95FramesToPaint(scores)}, worst ${Math.max(...scores.map((s) => s.framesToPaint))}); frames longer than 1.5R: ${longFrames.over}/${longFrames.of}, longest ${longFrames.max.toFixed(1)} ms (R=${R.toFixed(2)}); frame verdict ${summary.verdict}`);
        await subject.close();
      }
      // All soft, so that every check is made and a build that does not save while typing (the comparison) still
      // prints its figures. The line is printed after them, to end in what the checks said.
      expect.soft(Math.min(...saved), `saves while typing, per cadence: ${saved.join(", ")}`).toBeGreaterThanOrEqual(MIN_SAVES);
      // One event or one answer is not the thing measured: each save must have reached the page and, with a
      // pane or a block on screen, been answered.
      for (const { events, answered, warnings } of reruns) {
        expect.soft(events, "index events handed to the page").toBeGreaterThanOrEqual(MIN_SAVES);
        if (arm !== "closed") expect.soft(answered, `answered ${arm === "open" ? "backlinks reads" : "query runs"} on ${events} events`).toBeGreaterThanOrEqual(MIN_SAVES);
        if (arm === "open") expect.soft(warnings, `answered warnings reads on ${events} events`).toBeGreaterThanOrEqual(MIN_SAVES);
      }
      if (pane === "closed") expect.soft(readsSeen, "no backlinks reads with the pane closed").toEqual([0, 0]);
      judge(Math.min(...screens), () => {
        expect.soft(verdicts, "every cadence must be PASS; INDETERMINATE is not a pass").toEqual(["PASS", "PASS"]);
        expect.soft(worst).toBeGreaterThanOrEqual(SUBJECT_MIN_ON_TIME);
      });
      figures = `REAL-IPC ${SUBJECT_LABEL} [saves, ${title}] ${buildIdentity()}; n=${SUBJECT_KEYS} per cadence, load average ${os.loadavg().map((x) => x.toFixed(1)).join("/")} on ${os.cpus().length} CPUs: ${rows.join(" | ")}`;
    } finally {
      await bridge.stop();
    }
    // Printed once the bridge has stopped, so that no failure can come after a line that says there was none.
    const failed = test.info().errors.map((e) => (e.message ?? "").split("\n")[0].replace(/\u001b\[[0-9;]*m/g, ""));
    console.log(`${figures} | checks: ${failed.length ? `${failed.length} FAILED, so this is not a pass (${failed.join("; ")})` : "none failed"}`);
  });
}
