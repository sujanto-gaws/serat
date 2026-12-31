// What a theme switch costs on the 5,000-line note, and the ground colour of the first frame
// (theming study task 8, #369; NFR-USE-03, NFR-PRF-02, NFR-PRF-01; feeds #265). REPORT ONLY:
// nothing here is a budget, and headless Chromium is not WebView2 or WebKitGTK.
//
// `colorScheme` stands for what the engine's `prefers-color-scheme` reports. Where the native window
// theme reaches the media query it equals the forced theme; where it does not, it equals the OS.
import { test, expect, type Page } from "@playwright/test";
import os from "node:os";
import { openNoteForLatencyTest } from "./subject";

const SWITCH_ROUNDS = 10;
type Mode = "system" | "light" | "dark";
const load = () => `load ${os.loadavg()[0].toFixed(1)} on ${os.cpus().length} cores`;
const stats = (v: number[]) => {
  const s = [...v].sort((a, b) => a - b);
  return `median ${s[Math.floor(s.length / 2)].toFixed(1)} ms, max ${s[s.length - 1].toFixed(1)} ms (n=${s.length})`;
};
const ground = (page: Page) => page.evaluate(() => getComputedStyle(document.body).backgroundColor);

/** Clicks the status-strip control once. `frame` is from the click to the second animation frame
 * after it, by which the first frame in the new theme has been handed to the compositor. */
async function clickSwitch(page: Page): Promise<{ frame: number; gap: number }> {
  await page.evaluate(() => {
    (window as any).__themeSwitch = new Promise((resolve) => {
      window.addEventListener(
        "click",
        (e) => {
          const at: number[] = [];
          const tick = (t: number) => {
            at.push(t);
            if (t - e.timeStamp < 400) return void requestAnimationFrame(tick);
            const gaps = at.slice(1).map((v, i) => v - at[i]);
            resolve({ frame: at[1] - e.timeStamp, gap: Math.max(...gaps) });
          };
          requestAnimationFrame(tick);
        },
        { capture: true, once: true },
      );
    });
  });
  await page.getByTestId("theme-switch").click();
  return page.evaluate(() => (window as any).__themeSwitch);
}

/** The longest main-thread task of the renderer during one click, from a CDP trace, in ms. */
async function longestTask(page: Page): Promise<number> {
  const browser = page.context().browser()!;
  await browser.startTracing(page, { categories: ["toplevel", "devtools.timeline", "disabled-by-default-devtools.timeline"] });
  await clickSwitch(page);
  const events: any[] = JSON.parse((await browser.stopTracing()).toString()).traceEvents;
  const main = new Set(events.filter((e) => e.name === "thread_name" && e.args?.name === "CrRendererMain").map((e) => `${e.pid}:${e.tid}`));
  const tasks = events.filter((e) => e.ph === "X" && /RunTask$/.test(e.name) && main.has(`${e.pid}:${e.tid}`));
  expect(tasks.length, "the trace holds main-thread tasks").toBeGreaterThan(0);
  return Math.max(...tasks.map((e) => e.dur / 1000));
}

test("theme switch on the 5,000-line note (report only)", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  const subject = await openNoteForLatencyTest(page);
  // The cycle is System, Light, Dark. With a light OS, System to Light changes no colour: the control.
  const names = ["System to Light (no colour change, control)", "Light to Dark", "Dark to System (to light)"];
  for (const [what, measure] of [["frame", clickSwitch], ["task", longestTask]] as const) {
    const frames: number[][] = [[], [], []];
    const gaps: number[][] = [[], [], []];
    const before = load();
    for (let round = 0; round < (what === "frame" ? SWITCH_ROUNDS : 5); round++) {
      for (let step = 0; step < 3; step++) {
        const old = await ground(page);
        const result = await measure(page);
        if (typeof result === "number") frames[step].push(result);
        else {
          frames[step].push(result.frame);
          gaps[step].push(result.gap);
        }
        expect(await ground(page), names[step]).not.toBe(step === 0 ? "none" : old);
      }
    }
    names.forEach((name, i) => {
      if (what === "frame") console.log(`THEME switch ${name}: click to frame ${stats(frames[i])}; longest frame gap ${stats(gaps[i])}`);
      else console.log(`THEME switch ${name}: longest main-thread task (traced) ${stats(frames[i])}`);
    });
    console.log(`THEME ${what} pass: ${before} before, ${load()} after`);
  }
  await subject.close();
});

/** The mean luminance of each painted frame (0 to 255), decoded in a spare page. */
async function luminances(page: Page, pngs: string[]): Promise<number[]> {
  const spare = await page.context().browser()!.newPage();
  const out = await spare.evaluate(async (frames) => {
    const result: number[] = [];
    for (const data of frames) {
      const image = new Image();
      image.src = `data:image/png;base64,${data}`;
      await image.decode();
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 32;
      const context = canvas.getContext("2d")!;
      context.drawImage(image, 0, 0, 32, 32);
      const d = context.getImageData(0, 0, 32, 32).data;
      let sum = 0;
      for (let i = 0; i < d.length; i += 4) sum += 0.2126 * d[i] + 0.7152 * d[i + 1] + 0.0722 * d[i + 2];
      result.push(sum / 1024);
    }
    return result;
  }, pngs);
  await spare.close();
  return out;
}

for (const [os_, stored] of [["dark", "light"], ["light", "dark"]] as const) {
  for (const reaches of [false, true]) {
    const media = reaches ? stored : os_;
    test(`first frame: OS ${os_}, ${stored} forced, media query says ${media} (report only)`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: media });
      // What reaches the screen: every composited frame.
      const cdp = await page.context().newCDPSession(page);
      const painted: { data: string; at: number }[] = [];
      cdp.on("Page.screencastFrame", (f) => {
        painted.push({ data: f.data, at: f.metadata.timestamp! * 1000 });
        void cdp.send("Page.screencastFrameAck", { sessionId: f.sessionId }).catch(() => undefined);
      });
      await cdp.send("Page.startScreencast", { format: "png" });
      const settings = { live_preview: true, keybindings: [], theme: stored as Mode };
      const subject = await openNoteForLatencyTest(page, { uiSettings: settings });
      await expect.poll(() => page.evaluate(() => document.documentElement.dataset.theme)).toBe(stored);
      await page.waitForTimeout(500);
      await cdp.send("Page.stopScreencast");
      const origin = await page.evaluate(() => performance.timeOrigin);
      // Frames before the navigation are the blank page the test started on.
      const frames = painted.filter((f) => f.at >= origin);
      const lum = await luminances(page, frames.map((f) => f.data));
      const runs: { ground: string; at: number; frames: number }[] = [];
      lum.forEach((l, i) => {
        const g = l < 128 ? "dark" : "light";
        if (runs.at(-1)?.ground === g) runs.at(-1)!.frames++;
        else runs.push({ ground: g, at: frames[i].at - origin, frames: 1 });
      });
      expect(runs.at(-1)?.ground, "the forced theme is what stays on screen").toBe(stored);
      console.log(
        `THEME first frame: OS ${os_}, forced ${stored}, media query ${media}: painted ` +
          runs.map((r) => `${r.ground} from ${r.at.toFixed(0)} ms (${r.frames} frame(s))`).join(", then ") +
          `; ${load()}`,
      );
      await subject.close();
    });
  }
}
