// TC-198 (NFR-REL-01, US-07; PRD v1.27, ADR-0016; task #374): how much typing is lost when the
// built application is killed, or frozen and then killed, while the typing never pauses.
//
// The criterion: "the file is whole, holds an unbroken prefix of what was typed, and no missing
// input was typed more than 2 s, plus the time of a save then in progress, before the kill or
// freeze".
//
//   node bench/save-loss/tc198.mjs --app <serat> --driver <tauri-driver> [--native-driver <path>]
//
// Each trial is held to 2 s, plus the time so far of a save in progress at the kill (none: zero),
// plus 50 ms for what the script cannot measure: the page is read a few ms before the kill. A trial
// with a save over 1 s cannot pass, because a slow or hung save would widen or hide the loss.
// ("Plus the time of a save in progress" is the team's addition to the owner's 2 s and awaits the
// owner's confirmation, PRD v1.27.) `--self-test` runs only the checks of these judging rules, and
// `--only <part of a trial's name>` runs those trials alone, which is never a TC-198 result.
//
// The real binary and its real webview, driven over WebDriver (tauri-driver: WebKitWebDriver on
// Linux, msedgedriver on Windows) on a temporary vault. No dependencies. On Linux it needs a
// display (`xvfb-run -a node ...`). It kills only processes descended from the driver it started,
// each by its id. Exit 0 pass, 1 the criterion is broken, 2 it could not be measured.

import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const windows = process.platform === "win32";
const option = (name, fallback) => {
  const at = process.argv.indexOf(`--${name}`);
  return at < 0 ? fallback : process.argv[at + 1];
};
const APP = resolve(option("app", windows ? "target/release/serat.exe" : "target/release/serat"));
const DRIVER = option("driver", "tauri-driver");
const NATIVE = option("native-driver", undefined);
const ALLOWANCE_MS = 2000;
const RESOLUTION_MS = 50;
const MAX_SAVE_MS = 1000;
/** A gap between keys this long would let the 1 s idle save run: the trial proves nothing. */
const MAX_GAP_MS = 900;
const CADENCE_MS = 100;
/** The kill before a save is due: this long before the landing expected from the last two. */
const BEFORE_DUE_MS = 175;
/** A trial aimed just before a save must lose nearly the whole interval between saves. */
const SHORT_OF_INTERVAL_MS = 500;
const ONLY = option("only", undefined);
/** Printed with a note beyond this: a send that long after its oldest character, or a key that
 * waited that long for the page. Neither is a verdict; both are to be explained. */
const EXPLAIN_SEND_AGE_MS = ALLOWANCE_MS;
const EXPLAIN_KEY_DELAY_MS = RESOLUTION_MS;
const PORT = 4444;
const URL_ = `http://127.0.0.1:${PORT}`;
const HEAD = "# Typing\n\n";

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const token = (i) => `t${String(i).padStart(5, "0")} `;

// --- what is measured ----------------------------------------------------------------------------

/** What of `typed` the note holds after the kill. `body` is what follows the heading, or null if the
 * note is gone. `keyTimes[n]` is when character n of `typed` reached the page. The loss is the age,
 * at the kill, of the oldest character that is not on disk. */
function lossOf(body, typed, keyTimes, at) {
  const whole = body !== null && typed.startsWith(body);
  const kept = whole ? body.length : 0;
  const lossMs = kept < typed.length ? Math.max(0, at - (keyTimes[kept] ?? keyTimes[0] ?? at)) : 0;
  return { whole, kept, lossMs };
}

/** For each save, how old the oldest character the save before it did not take was when this one was
 * sent; the largest of them. This shows every save cycle, not only the one the kill fell in. A key
 * in the same millisecond as a send is counted as not taken, which can only read older. */
function oldestAtSend(keyTimes, saves) {
  let worst = 0;
  for (let k = 0; k < saves.length; k += 1) {
    const oldest = keyTimes.find((time) => k === 0 || time >= saves[k - 1].from);
    if (oldest !== undefined && oldest <= saves[k].from) worst = Math.max(worst, saves[k].from - oldest);
  }
  return worst;
}

// --- the judging rules ---------------------------------------------------------------------------

/** FAIL: the criterion is broken. INVALID: the trial cannot show that it holds. A loss beyond the
 * bound or a torn file is a FAIL whatever else went wrong with the trial. */
function judge(r) {
  const bound = r.control ? 0 : ALLOWANCE_MS + (r.inProgressMs ?? 0) + RESOLUTION_MS;
  const reasons = [];
  if (!r.whole) reasons.push("torn or not a prefix");
  if (r.whileFrozen === false) reasons.push("the file changed while frozen");
  if (r.lossMs > bound) reasons.push("loss over the bound");
  if (reasons.length) return { bound, verdict: "FAIL", reasons };
  if (r.longestSaveMs > MAX_SAVE_MS) reasons.push(`a save over ${MAX_SAVE_MS} ms; ${r.lossMs} ms of typing lost`);
  if (r.maxGapMs > MAX_GAP_MS) reasons.push("a gap between keys long enough for the idle save");
  if (!r.timed) reasons.push("not every token was timed in the page");
  // The control must also show that a save is seen, or the save columns mean nothing.
  if (r.control && r.saves === 0) reasons.push("no save seen");
  // A process that lived on may have saved after the reading, which hides loss.
  if (r.survivors === null) reasons.push("the processes could not be listed after the kill");
  if (r.survivors) reasons.push(`${r.survivors} processes outlived the kill`);
  if (r.beforeDue) {
    if (r.intervalMs === undefined) reasons.push("no two saves to take the interval from");
    else if (r.anotherSave) reasons.push("another save landed before the kill");
    else if (r.lossMs < r.intervalMs - SHORT_OF_INTERVAL_MS) {
      reasons.push(`lost ${r.lossMs} ms, far below the ${r.intervalMs} ms between saves`);
    }
  }
  if (reasons.length) return { bound, verdict: "INVALID", reasons };
  // A pass says what it rests on. The loss is read up to just before the signal, so the notes allow
  // for the time the signal took.
  const atMost = r.lossMs + (r.signalMs ?? 0);
  if (!r.control && atMost > ALLOWANCE_MS) {
    const needsAddition = atMost > ALLOWANCE_MS + RESOLUTION_MS;
    if (needsAddition) reasons.push("needs the save in progress (our addition)");
    if (!needsAddition || atMost > ALLOWANCE_MS + (r.inProgressMs ?? 0)) reasons.push("within the resolution");
  }
  return { bound, verdict: "pass", reasons };
}

const worded = ({ verdict, reasons }) =>
  verdict === "pass" ? [verdict, ...reasons].join(", ") : `${verdict}: ${reasons.join(", ")}`;

const exitCode = (verdicts) => (verdicts.includes("FAIL") ? 1 : verdicts.includes("INVALID") ? 2 : 0);

/** Invented trials the rules must judge as stated. */
function selfTest() {
  const good = { control: false, whole: true, whileFrozen: null, timed: true, maxGapMs: 150, saves: 3, longestSaveMs: 20, inProgressMs: undefined, lossMs: 1900 };
  const cases = [
    ["a good trial", {}, "pass"],
    ["one slow early save must not widen the bound", { longestSaveMs: 3000, lossMs: 5000 }, "FAIL"],
    ["a save that hangs must not let 12 s of loss pass", { longestSaveMs: 10000, inProgressMs: 10000, lossMs: 12000 }, "INVALID"],
    ["a slow save cannot pass even with little lost", { longestSaveMs: 1500, lossMs: 100 }, "INVALID"],
    ["10 ms over 2 s is within the resolution", { lossMs: 2010 }, "pass, within the resolution"],
    ["a slow signal can put a pass over 2 s", { lossMs: 1995, signalMs: 20 }, "pass, within the resolution"],
    ["51 ms over 2 s with no save running", { lossMs: 2051 }, "FAIL"],
    ["a running save adds its time so far", { inProgressMs: 400, longestSaveMs: 400, lossMs: 2300 }, "pass, needs the save in progress (our addition)"],
    ["a running save and the resolution both", { inProgressMs: 400, longestSaveMs: 400, lossMs: 2420 }, "pass, needs the save in progress (our addition), within the resolution"],
    ["a torn file", { whole: false }, "FAIL"],
    ["a file that changed while frozen", { whileFrozen: false }, "FAIL"],
    ["a control that loses text after a pause", { control: true, lossMs: 300 }, "FAIL"],
    ["a control that saw no save", { control: true, lossMs: 0, saves: 0 }, "INVALID"],
    ["a key gap that lets the idle save run", { maxGapMs: 1200 }, "INVALID"],
    ["a long key gap must not hide a loss over the bound", { maxGapMs: 1200, lossMs: 5000 }, "FAIL"],
    ["tokens not timed in the page cannot pass", { timed: false }, "INVALID"],
    ["a process that outlived the kill", { survivors: 1 }, "INVALID"],
    ["processes that could not be listed", { survivors: null }, "INVALID"],
    ["a kill just before a save is due", { beforeDue: true, intervalMs: 1900, lossMs: 1700 }, "pass"],
    ["another save landed before the kill", { beforeDue: true, intervalMs: 1900, lossMs: 1700, anotherSave: true }, "INVALID"],
    ["the kill came just after the save", { beforeDue: true, intervalMs: 1900, lossMs: 200 }, "INVALID"],
    ["no interval was measured", { beforeDue: true, lossMs: 100 }, "INVALID"],
    ["a clock over 2 s is caught just before its save", { beforeDue: true, intervalMs: 2600, lossMs: 2400 }, "FAIL"],
  ];
  // A pass is compared with all its notes, the others by verdict.
  const wrong = cases.filter(([, change, want]) => {
    const judged = judge({ ...good, ...change });
    return (judged.verdict === "pass" ? worded(judged) : judged.verdict) !== want;
  });
  // The loss clock, on three tokens whose every key time is known: character n at 1000 + 40 n,
  // with 500 ms more before the second token.
  const typed = "t00000 t00001 t00002 ";
  const times = [...typed].map((_, n) => 1000 + 40 * n + (n >= 7 ? 500 : 0));
  const clock = [
    ["a token cut by a save is timed from its first missing character", typed.slice(0, 10), 3000 - 1900],
    ["a whole missing token", typed.slice(0, 14), 3000 - 2060],
    ["a save that ends exactly between two tokens", typed.slice(0, 7), 3000 - 1780],
    ["only the last character missing", typed.slice(0, 20), 3000 - 2300],
    ["nothing missing", typed, 0],
  ];
  for (const [name, body, lossMs] of clock) {
    const measured = lossOf(body, typed, times, 3000);
    if (!measured.whole || measured.lossMs !== lossMs) wrong.push([name]);
  }
  const gone = lossOf(null, typed, times, 3000);
  const torn = lossOf("t00000 x", typed, times, 3000);
  if (gone.whole || gone.lossMs !== 2000 || judge({ ...good, ...gone }).verdict !== "FAIL") wrong.push(["a note that is gone"]);
  if (torn.whole) wrong.push(["a note that is not a prefix"]);
  if (torn.lossMs !== 2000) wrong.push(["a torn note's loss is timed from the first key"]);
  if (lossOf(`${typed}x`, typed, times, 3000).whole) wrong.push(["a file longer than the typed text is not whole"]);
  // Sends at 2800 and 3600: the first takes every key up to it, the second must reach back to the
  // first key after 2800.
  const sends = oldestAtSend([1000, 1100, 2900, 3000], [{ from: 2800 }, { from: 3600 }]);
  if (sends !== 1800 || oldestAtSend([1000, 2900], [{ from: 2800 }, { from: 5100 }]) !== 2200) wrong.push(["the age at a send"]);
  const slow = worded(judge({ ...good, longestSaveMs: 10000, inProgressMs: 10000, lossMs: 12000 }));
  if (slow !== `INVALID: a save over ${MAX_SAVE_MS} ms; 12000 ms of typing lost`) wrong.push(["the loss beside a slow save"]);
  if (exitCode(["pass", "INVALID", "FAIL"]) !== 1 || exitCode(["pass", "INVALID"]) !== 2) wrong.push(["exit codes"]);
  if (wrong.length) throw new Error(`the judging rules are wrong: ${wrong.map(([name]) => name).join("; ")}`);
  return cases.length + clock.length + 5;
}

// --- processes: only descendants of the driver this script started ------------------------------

/** Windows: one PowerShell kept open, so that a suspend or a kill takes milliseconds, not the
 * half second a new one takes to start. */
let helper = null;
function startHelper() {
  const script = `
$sig = '[DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h);'
$nt = Add-Type -MemberDefinition $sig -Name Nt -Namespace Tc198 -PassThru
while ($line = [Console]::In.ReadLine()) {
  $verb, $ids = $line.Split(' ')
  if ($verb -eq 'list') {
    $all = Get-CimInstance Win32_Process | Where-Object CreationDate | ForEach-Object { "$($_.ProcessId),$($_.ParentProcessId),$($_.Name),$([long]($_.CreationDate.ToFileTimeUtc() / 10000))" }
    [Console]::Out.WriteLine(($all -join ';'))
  } else {
    foreach ($entry in $ids) {
      try {
        $id, $born = $entry.Split(':')
        $p = [System.Diagnostics.Process]::GetProcessById([int]$id)
        # The id may have passed to another process: touch only the one that was listed.
        if ([Math]::Abs([long]($p.StartTime.ToFileTimeUtc() / 10000) - [long]$born) -gt 100) { continue }
        if ($verb -eq 'suspend') { [void]$nt::NtSuspendProcess($p.Handle) } else { $p.Kill() }
      } catch {}
    }
    [Console]::Out.WriteLine('ok')
  }
}`;
  const file = join(mkdtempSync(join(tmpdir(), "tc198-ps-")), "helper.ps1");
  writeFileSync(file, script);
  const child = spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", file], {
    stdio: ["pipe", "pipe", "inherit"],
  });
  const lines = createInterface({ input: child.stdout });
  const waiting = [];
  lines.on("line", (line) => waiting.shift()?.(line));
  return {
    ask: (line) => new Promise((done) => (waiting.push(done), child.stdin.write(`${line}\n`))),
    stop: () => child.stdin.end(),
  };
}

async function processes() {
  if (windows) {
    return (await helper.ask("list")).split(";").map((row) => {
      const [pid, ppid, name, born] = row.split(",");
      return { pid: Number(pid), ppid: Number(ppid), name, born: Number(born) };
    });
  }
  return readdirSync("/proc")
    .filter((entry) => /^\d+$/.test(entry))
    .flatMap((entry) => stat(Number(entry)) ?? []);
}

/** One Linux process: its parent, its name and when it started (clock ticks after boot). */
function stat(pid) {
  try {
    const text = readFileSync(`/proc/${pid}/stat`, "utf8");
    const close = text.lastIndexOf(")");
    const rest = text.slice(close + 2).split(" ");
    return { pid, ppid: Number(rest[1]), name: text.slice(text.indexOf("(") + 1, close), born: Number(rest[19]), state: rest[0] };
  } catch {
    return undefined;
  }
}

/** `root` and its descendants. A child is never older than its parent: an older process that names
 * it as parent belongs to an earlier holder of that id and is not ours. */
function below(all, root) {
  const found = [root];
  for (let i = 0; i < found.length; i += 1) {
    found.push(...all.filter((p) => p.ppid === found[i].pid && p.born >= found[i].born));
  }
  return found;
}

/** The driver this script started and everything under it. */
async function driverTree(driverPid) {
  const all = await processes();
  const root = all.find((p) => p.pid === driverPid);
  return root ? below(all, root) : [];
}

/** The application and everything it started: what "every process of the application" means. */
async function applicationOf(driverPid) {
  const mine = await driverTree(driverPid);
  const name = basename(APP).slice(0, windows ? undefined : 15);
  const app = mine.find((p) => p.name === name);
  if (!app) throw new Error(`no ${name} below the driver: ${mine.map((p) => p.name).join(" ")}`);
  return below(mine, app);
}

async function signal(tree, kind) {
  if (windows) {
    return void (await helper.ask(`${kind} ${tree.map((p) => `${p.pid}:${p.born}`).join(" ")}`));
  }
  for (const { pid, born } of tree) {
    if (stat(pid)?.born !== born) continue; // gone, or the id is another process's now
    try {
      process.kill(pid, kind === "suspend" ? "SIGSTOP" : "SIGKILL");
    } catch {
      // Already gone.
    }
  }
}

/** Which of `tree` are still running. A dead process its parent has not collected is not. */
async function survivorsOf(tree) {
  const all = await processes();
  // A list without this script is no list: it would read as "nothing left".
  if (!all.some((p) => p.pid === process.pid)) return null;
  return tree.filter(({ pid, born }) => all.some((p) => p.pid === pid && p.born === born && p.state !== "Z"));
}

// --- WebDriver ----------------------------------------------------------------------------------

async function call(method, path, body, ms = 30_000) {
  const response = await fetch(`${URL_}${path}`, {
    method,
    headers: { "content-type": "application/json" },
    body: body && JSON.stringify(body),
    signal: AbortSignal.timeout(ms),
  });
  const { value } = await response.json();
  if (!response.ok) throw new Error(`${method} ${path}: ${value?.error}: ${value?.message}`);
  return value;
}

const script = (session, source) => call("POST", `/session/${session}/execute/sync`, { script: source, args: [] });

const keys = (session, list) =>
  call("POST", `/session/${session}/actions`, {
    actions: [{ type: "key", id: "keyboard", actions: list }],
  });
const press = (text) => [...text].flatMap((c) => [{ type: "keyDown", value: c }, { type: "keyUp", value: c }]);

/** The editor is inside a shadow root (CodeMirrorEditor.vue). */
const CONTENT = `document.querySelector(".cm-editor-host")?.shadowRoot?.querySelector(".cm-content")`;

/** Records, in the page and on the same clock as this script, when each character reached the
 * editor (its `keydown`), how long the longest one waited for the page, and when each save began and
 * was answered. The save is watched at `fetch`, which carries Tauri's calls;
 * `__TAURI_INTERNALS__.invoke` cannot be replaced. */
const WATCH = `
  const seen = (window.__tc198 = { keys: [], saves: [], delayMs: 0 });
  ${CONTENT}.addEventListener("keydown", (e) => {
    if (e.key.length !== 1) return;
    seen.keys.push(Date.now());
    seen.delayMs = Math.max(seen.delayMs, Math.round(performance.now() - e.timeStamp));
  }, true);
  const fetch = window.fetch;
  window.fetch = function (input, ...rest) {
    const answer = fetch.call(this, input, ...rest);
    if (String(input?.url ?? input).includes("save_patch")) {
      const save = { from: Date.now() };
      seen.saves.push(save);
      answer.then(() => (save.to = Date.now()), () => (save.to = Date.now()));
    }
    return answer;
  };`;

// --- one trial -----------------------------------------------------------------------------------

/** The note's modification time, or undefined while it is not there. */
function modified(path) {
  try {
    return statSync(path).mtimeMs;
  } catch {
    return undefined;
  }
}

/** The note's text, or null if it is gone: after a kill that is the worst result, not an error. */
function textOf(path) {
  try {
    return readFileSync(path, "utf8");
  } catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
}

async function trial(plan) {
  const home = mkdtempSync(join(tmpdir(), "tc198-"));
  const vault = join(home, "vault");
  const note = join(vault, "note.md");
  mkdirSync(vault);
  writeFileSync(note, HEAD);
  const driver = spawn(DRIVER, ["--port", String(PORT), "--native-port", String(PORT + 1), ...(NATIVE ? ["--native-driver", NATIVE] : [])], {
    stdio: ["ignore", "ignore", "inherit"],
    env: {
      ...process.env,
      XDG_CONFIG_HOME: join(home, "config"),
      XDG_DATA_HOME: join(home, "data"),
      XDG_CACHE_HOME: join(home, "cache"),
    },
  });
  let noDriver;
  driver.on("error", (error) => (noDriver = error));
  let tree = [];
  let watch;
  try {
    for (let i = 0; ; i += 1) {
      if (noDriver) throw new Error(`the driver did not start: ${noDriver.message}`);
      try {
        await call("GET", "/status", undefined, 1000);
        break;
      } catch (error) {
        if (i > 100) throw error;
        await sleep(100);
      }
    }
    const opened = await call(
      "POST",
      "/session",
      {
        capabilities: {
          alwaysMatch: {
            browserName: "wry",
            "tauri:options": { application: APP, args: ["--vault", vault, "--open", "note.md"] },
          },
        },
      },
      60_000,
    );
    const session = opened.sessionId;
    for (let i = 0; ; i += 1) {
      if (await script(session, `return ${CONTENT}?.textContent.includes("Typing") === true`)) break;
      if (i > 300) {
        const shown = await script(session, "return document.body?.innerText.slice(0, 600)");
        throw new Error(`the note never opened in the editor; the window shows: ${shown}`);
      }
      await sleep(100);
    }
    await script(session, `${CONTENT}.focus()`);
    await script(session, WATCH);
    // Ctrl+End: the end of the note.
    await keys(session, [
      { type: "keyDown", value: "\uE009" },
      { type: "keyDown", value: "\uE010" },
      { type: "keyUp", value: "\uE010" },
      { type: "keyUp", value: "\uE009" },
    ]);
    tree = await applicationOf(driver.pid);

    /** `[sent, acknowledged]` of each token. */
    const sent = [];
    const start = Date.now();
    /** The note's modification times, one for each save that landed, watched apart from the typing. */
    const landings = [];
    let written = modified(note);
    watch = setInterval(() => {
      const now = modified(note);
      // Missing for a moment (a file being replaced): look again on the next tick.
      if (now !== undefined && now !== written) landings.push((written = now));
    }, 5);
    const late = () => landings.filter((time) => time - start >= plan.atSave);
    let deadline;
    let intervalMs;
    let lastLanding;
    for (let i = 0; ; i += 1) {
      const before = Date.now();
      await keys(session, press(token(i)));
      sent.push([before, Date.now()]);
      const elapsed = Date.now() - start;
      if (plan.atSave === undefined) {
        if (elapsed >= plan.after) break;
        await sleep(Math.max(0, before + CADENCE_MS - Date.now()));
        continue;
      }
      while (Date.now() < before + CADENCE_MS && !(late().length && !plan.beforeDue)) await sleep(5);
      if (!plan.beforeDue && late().length) break;
      if (plan.beforeDue && deadline === undefined && late().length >= 2) {
        const [first, second] = late();
        intervalMs = Math.round(second - first);
        lastLanding = second;
        deadline = second + intervalMs - BEFORE_DUE_MS;
      }
      // Stop a little early: a key in flight must not carry the kill past its time.
      if (deadline !== undefined && Date.now() >= deadline - 150) break;
      if (elapsed >= plan.atSave + 8000) break;
    }
    if (plan.pause) await sleep(plan.pause);
    const { keys: typedAt, saves, delayMs } = await script(session, "return window.__tc198");
    if (deadline !== undefined) await sleep(Math.max(0, deadline - Date.now()));

    const at = Date.now();
    let whileFrozen = null;
    let signalMs;
    if (plan.freeze) {
      await signal(tree, "suspend");
      signalMs = Date.now() - at;
      const frozen = textOf(note);
      await sleep(plan.freeze);
      whileFrozen = frozen === textOf(note);
    }
    await signal(tree, "kill");
    signalMs ??= Date.now() - at;
    await sleep(500);
    clearInterval(watch);
    const survivors = (await survivorsOf(tree))?.length ?? null;

    // The gap rule reads the start of each token, with the last gap up to the kill (not after a
    // deliberate pause).
    const starts = typedAt.filter((_, n) => n % token(0).length === 0);
    const times = plan.pause ? starts : [...starts, at];
    const maxGap = Math.max(0, ...times.slice(1).map((t, i) => t - times[i]));
    const text = textOf(note);
    const typed = sent.map((_, i) => token(i)).join("");
    // The token in flight at the kill may have partly arrived; nothing after it was sent.
    const body = text?.startsWith(HEAD) ? text.slice(HEAD.length) : null;
    const { whole, kept: keptChars, lossMs } = lossOf(body, typed, typedAt, at);
    const kept = Math.floor(keptChars / token(0).length);
    // A save not yet answered at the kill was in progress for at least this long.
    const saveMs = Math.max(0, ...saves.map((s) => (s.to ?? at) - s.from));
    return {
      name: plan.name,
      typedMs: at - start - (plan.pause ?? 0),
      tokens: sent.length,
      lost: sent.length - kept,
      cutKept: keptChars % token(0).length,
      oldestAtSendMs: oldestAtSend(typedAt, saves),
      keyDelayMs: delayMs,
      lossMs,
      signalMs,
      survivors,
      beforeDue: plan.beforeDue === true,
      intervalMs,
      anotherSave: lastLanding !== undefined && modified(note) !== lastLanding,
      dueInMs: deadline === undefined ? undefined : Math.round(deadline + BEFORE_DUE_MS - at),
      saves: saves.length,
      longestSaveMs: saveMs,
      inProgressMs: saves.filter((s) => s.to === undefined).map((s) => at - s.from)[0],
      timed: typedAt.length === typed.length,
      maxGapMs: maxGap,
      whole,
      whileFrozen,
      processes: tree.map((p) => p.name).join(" "),
    };
  } finally {
    clearInterval(watch);
    await signal(tree, "kill");
    if (driver.pid) await signal((await driverTree(driver.pid)).reverse(), "kill");
    await sleep(300);
    rmSync(home, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  }
}

// --- the run -------------------------------------------------------------------------------------

const PLANS = [
  // Control: with a pause the idle save runs, so nothing is lost. It shows the harness can see a save.
  { name: "control: 1.5 s, then a 2.5 s pause", after: 1500, pause: 2500, control: true },
  { name: "kill at 3 s", after: 3000 },
  { name: "kill at 6 s", after: 6000 },
  { name: "kill at 7.3 s", after: 7300 },
  { name: "kill at 12 s", after: 12000 },
  { name: "kill as a save lands (from 5 s)", atSave: 5000 },
  { name: "kill just before the next save is due", atSave: 5000, beforeDue: true },
  { name: "freeze at 5 s, kill 4 s later", after: 5000, freeze: 4000 },
  { name: "freeze at 8.7 s, kill 4 s later", after: 8700, freeze: 4000 },
];

let checked;
try {
  checked = selfTest();
} catch (error) {
  console.error(error.message);
  process.exit(2);
}
if (process.argv.includes("--self-test")) {
  console.log(`TC-198 judging rules: ${checked} invented trials judged as stated`);
  process.exit(0);
}

/** What was measured, so that an old build cannot pass for a new one. */
function identity() {
  let app = "unreadable";
  try {
    app = createHash("sha256").update(readFileSync(APP)).digest("hex");
  } catch {
    // The trials will say why.
  }
  const git = (...args) => {
    try {
      return execFileSync("git", ["-C", dirname(fileURLToPath(import.meta.url)), ...args], { encoding: "utf8" }).trim();
    } catch {
      return "unknown";
    }
  };
  const changed = git("status", "--porcelain", "--untracked-files=no") ? " with uncommitted changes" : "";
  return `app sha256=${app}  checkout of this script=${git("rev-parse", "HEAD")}${changed}`;
}

const chosen = PLANS.filter((plan) => !ONLY || plan.name.includes(ONLY));
if (chosen.length === 0) {
  console.error(`no trial is named like "${ONLY}"`);
  process.exit(2);
}

if (windows) helper = startHelper();
const verdicts = [];
let code = 2;
try {
  console.log(`TC-198  platform=${process.platform}  bound=${ALLOWANCE_MS} ms + save in progress at the kill (our addition, awaiting the owner) + ${RESOLUTION_MS} ms`);
  console.log(identity());
  console.log("| trial | typed ms | tokens | lost | chars kept of the cut token | oldest lost char, ms before | signal sent, ms later | bound ms | saves | longest save ms | save in progress at the kill, ms so far | ms between saves | killed ms before the next was due | max key gap ms | oldest char at a send, ms | longest keydown delay ms | file | verdict |");
  console.log("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
  let processNames;
  for (const plan of chosen) {
    const r = { ...(await trial(plan)), control: plan.control === true };
    const judged = judge(r);
    verdicts.push(judged.verdict);
    processNames = r.processes;
    console.log(
      `| ${r.name} | ${r.typedMs} | ${r.tokens} | ${r.lost} | ${r.cutKept} | ${r.lossMs} | ${r.signalMs} | ${judged.bound} | ${r.saves} | ${r.longestSaveMs} | ${r.inProgressMs ?? "none"} | ${r.intervalMs ?? "-"} | ${r.dueInMs ?? "-"} | ${r.maxGapMs} | ${r.oldestAtSendMs}${r.oldestAtSendMs > EXPLAIN_SEND_AGE_MS ? " EXPLAIN" : ""} | ${r.keyDelayMs}${r.keyDelayMs > EXPLAIN_KEY_DELAY_MS ? " EXPLAIN" : ""} | ${r.whole ? "whole" : "TORN"} | ${worded(judged)} |`,
    );
  }
  console.log(`processes killed: ${processNames}`);
  code = exitCode(verdicts);
} catch (error) {
  console.error(error);
  // A trial that could not be run does not undo a FAIL already seen.
  code = verdicts.includes("FAIL") ? 1 : 2;
}
if (ONLY) {
  code = code === 1 ? 1 : 2;
  console.log(`PARTIAL run of the trials named like "${ONLY}": not a TC-198 result`);
}
console.log(code === 0 ? "TC-198 PASS" : code === 1 ? "TC-198 FAIL" : "TC-198 NOT MEASURED");
helper?.stop();
process.exit(code);
