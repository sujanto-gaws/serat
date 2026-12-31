// TC-198 (NFR-REL-01, US-07; PRD v1.27, ADR-0016; task #374): how much typing is lost when the
// built application is killed, or frozen and then killed, while the typing never pauses.
//
// The criterion: "the file is whole, holds an unbroken prefix of what was typed, and no missing
// input was typed more than 2 s, plus the time of a save then in progress, before the kill or
// freeze".
//
//   node bench/save-loss/tc198.mjs --app <serat> --driver <tauri-driver> [--native-driver <path>]
//
// The bound each trial is held to is 2 s plus its longest save. That is more lenient than the
// criterion's words when no save was in progress at the kill, by no more than that save: the page
// is read a few ms before the kill, so this script cannot say to the ms whether one had started.
// The table prints the loss and the save in progress, so the strict figure can be read off it.
//
// The real binary and its real webview, driven over WebDriver (tauri-driver: WebKitWebDriver on
// Linux, msedgedriver on Windows) on a temporary vault. No dependencies. On Linux it needs a
// display (`xvfb-run -a node ...`). It kills only processes descended from the driver it started,
// each by its id. Exit 0 pass, 1 the criterion is broken, 2 it could not be measured.

import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { createInterface } from "node:readline";

const windows = process.platform === "win32";
const option = (name, fallback) => {
  const at = process.argv.indexOf(`--${name}`);
  return at < 0 ? fallback : process.argv[at + 1];
};
const APP = resolve(option("app", windows ? "target/release/serat.exe" : "target/release/serat"));
const DRIVER = option("driver", "tauri-driver");
const NATIVE = option("native-driver", undefined);
const ALLOWANCE_MS = 2000;
/** A gap between keys this long would let the 1 s idle save run: the trial proves nothing. */
const MAX_GAP_MS = 900;
const CADENCE_MS = 100;
const PORT = 4444;
const URL_ = `http://127.0.0.1:${PORT}`;
const HEAD = "# Typing\n\n";

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const token = (i) => `t${String(i).padStart(5, "0")} `;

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
    $all = Get-CimInstance Win32_Process | ForEach-Object { "$($_.ProcessId),$($_.ParentProcessId),$($_.Name)" }
    [Console]::Out.WriteLine(($all -join ';'))
  } else {
    foreach ($id in $ids) {
      try {
        $p = [System.Diagnostics.Process]::GetProcessById([int]$id)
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
      const [pid, ppid, name] = row.split(",");
      return { pid: Number(pid), ppid: Number(ppid), name };
    });
  }
  return readdirSync("/proc")
    .filter((entry) => /^\d+$/.test(entry))
    .flatMap((entry) => {
      try {
        const stat = readFileSync(`/proc/${entry}/stat`, "utf8");
        const close = stat.lastIndexOf(")");
        const rest = stat.slice(close + 2).split(" ");
        return [{ pid: Number(entry), ppid: Number(rest[1]), name: stat.slice(stat.indexOf("(") + 1, close) }];
      } catch {
        return [];
      }
    });
}

function below(all, root) {
  const found = [root];
  for (let i = 0; i < found.length; i += 1) found.push(...all.filter((p) => p.ppid === found[i].pid));
  return found;
}

/** The application and everything it started: what "every process of the application" means. */
async function applicationOf(driverPid) {
  const all = await processes();
  const mine = below(all, { pid: driverPid, ppid: 0, name: "driver" });
  const name = basename(APP).slice(0, windows ? undefined : 15);
  const app = mine.find((p) => p.name === name);
  if (!app) throw new Error(`no ${name} below the driver: ${mine.map((p) => p.name).join(" ")}`);
  return below(all, app);
}

async function signal(tree, kind) {
  if (windows) return void (await helper.ask(`${kind} ${tree.map((p) => p.pid).join(" ")}`));
  for (const { pid } of tree) {
    try {
      process.kill(pid, kind === "suspend" ? "SIGSTOP" : "SIGKILL");
    } catch {
      // Already gone.
    }
  }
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

/** Records, in the page and on the same clock as this script, when each token reached the editor
 * (the keydown of its "t") and when each save began and was answered. The save is watched at
 * `fetch`, which carries Tauri's calls; `__TAURI_INTERNALS__.invoke` cannot be replaced. */
const WATCH = `
  const seen = (window.__tc198 = { keys: [], saves: [] });
  ${CONTENT}.addEventListener("keydown", (e) => e.key === "t" && seen.keys.push(Date.now()), true);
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
  let tree = [];
  try {
    for (let i = 0; ; i += 1) {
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
    let maxGap = 0;
    let written = statSync(note).mtimeMs;
    let landedAt;
    const start = Date.now();
    for (let i = 0; ; i += 1) {
      const before = Date.now();
      if (i > 0) maxGap = Math.max(maxGap, before - sent[i - 1][0]);
      await keys(session, press(token(i)));
      sent.push([before, Date.now()]);
      const elapsed = Date.now() - start;
      if (plan.atSave !== undefined) {
        // Watch the file between keys, and kill the moment a save lands.
        while (Date.now() < before + CADENCE_MS) {
          if (elapsed >= plan.atSave && statSync(note).mtimeMs !== written) break;
          await sleep(5);
        }
        if (statSync(note).mtimeMs !== written) {
          written = statSync(note).mtimeMs;
          if (elapsed >= plan.atSave) landedAt ??= Date.now();
        }
        const due = landedAt !== undefined && Date.now() - landedAt >= (plan.then ?? 0);
        if (due || elapsed >= plan.atSave + 6000) break;
      } else {
        if (elapsed >= plan.after) break;
        await sleep(Math.max(0, before + CADENCE_MS - Date.now()));
      }
    }
    if (plan.pause) await sleep(plan.pause);
    const { keys: typedAt, saves } = await script(session, "return window.__tc198");

    const at = Date.now();
    let whileFrozen = null;
    if (plan.freeze) {
      await signal(tree, "suspend");
      const frozen = readFileSync(note, "utf8");
      await sleep(plan.freeze);
      whileFrozen = frozen === readFileSync(note, "utf8");
    }
    await signal(tree, "kill");
    await sleep(500);

    const text = readFileSync(note, "utf8");
    const typed = sent.map((_, i) => token(i)).join("");
    const body = text.slice(HEAD.length);
    // The token in flight at the kill may have partly arrived; nothing after it was sent.
    const whole = text.startsWith(HEAD) && typed.startsWith(body);
    const kept = whole ? Math.floor(body.length / token(0).length) : 0;
    const lossMs = kept < sent.length ? Math.max(0, at - (typedAt[kept] ?? sent[kept][0])) : 0;
    // A save not yet answered at the kill was in progress for at least this long.
    const saveMs = Math.max(0, ...saves.map((s) => (s.to ?? at) - s.from));
    return {
      name: plan.name,
      typedMs: at - start - (plan.pause ?? 0),
      tokens: sent.length,
      lost: sent.length - kept,
      lossMs,
      saves: saves.length,
      longestSaveMs: saveMs,
      inProgressMs: saves.filter((s) => s.to === undefined).map((s) => at - s.from)[0],
      timed: typedAt.length === sent.length,
      maxGapMs: maxGap,
      whole,
      whileFrozen,
      processes: tree.map((p) => p.name).join(" "),
    };
  } finally {
    await signal(tree, "kill");
    for (const left of below(await processes(), { pid: driver.pid, ppid: 0 }).reverse()) await signal([left], "kill");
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
  { name: "kill just before the next save is due", atSave: 5000, then: 1800 },
  { name: "freeze at 5 s, kill 4 s later", after: 5000, freeze: 4000 },
  { name: "freeze at 8.7 s, kill 4 s later", after: 8700, freeze: 4000 },
];

if (windows) helper = startHelper();
const results = [];
let code = 0;
try {
  for (const plan of PLANS) results.push({ ...(await trial(plan)), control: plan.control === true });
  console.log(`TC-198  platform=${process.platform}  bound=${ALLOWANCE_MS} ms plus the trial's longest save`);
  console.log("| trial | typed ms | tokens | lost | oldest lost, ms before | bound ms | saves | longest save ms | save in progress at the kill, ms so far | max key gap ms | file | verdict |");
  console.log("|---|---|---|---|---|---|---|---|---|---|---|---|");
  for (const r of results) {
    // The control must also show that a save is seen, or the longest-save column means nothing.
    const invalid = r.maxGapMs > MAX_GAP_MS || !r.timed || (r.control && r.saves === 0);
    const limit = r.control ? 0 : ALLOWANCE_MS + r.longestSaveMs;
    const broken = !r.whole || r.lossMs > limit || r.whileFrozen === false;
    r.verdict = invalid ? "INVALID" : broken ? "FAIL" : "pass";
    if (invalid || (r.control && broken)) code = 2;
    else if (broken && code === 0) code = 1;
    console.log(
      `| ${r.name} | ${r.typedMs} | ${r.tokens} | ${r.lost} | ${r.lossMs} | ${limit} | ${r.saves} | ${r.longestSaveMs} | ${r.inProgressMs ?? "none"} | ${r.maxGapMs} | ${r.whole ? "whole" : "TORN"} | ${r.verdict} |`,
    );
  }
  console.log(`processes killed: ${results.at(-1).processes}`);
  console.log(code === 0 ? "TC-198 PASS" : code === 1 ? "TC-198 FAIL" : "TC-198 NOT MEASURED");
} catch (error) {
  console.error(error);
  code = 2;
}
helper?.stop();
process.exit(code);
