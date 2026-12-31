// The type warning bar's layout (task #370; screens/type-warnings.md; FR-STR-01, NFR-PRF-02, NFR-USE-01, US-09),
// on the built bundle (crates/serat-app/webview) in Chromium against a mocked backend. A correctness check, not a
// budget, and nothing here is timed. It says nothing of WebKitGTK or WebView2.
import { test, expect, type Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DIST = path.join(path.dirname(fileURLToPath(import.meta.url)), "../../../crates/serat-app/webview");
const ORIGIN = "http://serat.test";

const missing = (field: string) => ({ kind: "missing", field });
const WARNINGS = [missing("a-rather-long-field-name"), missing("another-long-field-name"), missing("owner"), missing("due")];
const many = Array.from({ length: 30 }, (_, i) => missing(`field-${i}`));

/** Runs in the page before the bundle. No warnings until `__warn` gives some. */
function mock(): void {
  const w = window as any;
  const note = w.__name ?? "A note with a fairly long name.md";
  w.__SERAT_BOOT__ = { vault: "/demo/vault", vault_id: "v1", open: note, settings_problems: [] };
  w.__warnings = [];
  w.__asked = 0;
  w.__hash = "h0";
  let id = 0;
  const callbacks = new Map<number, (event: unknown) => void>();
  const listeners = new Map<string, number[]>();
  const answers: Record<string, unknown> = {
    index_status: { vault_id: "v1", state: { kind: "ready", note_count: 1 } },
    mark_first_paint: 1,
    mark_vault_usable: 2,
    resolve_links: [],
    read_file: { path: note, hash: "h0", text: Array.from({ length: 200 }, (_, i) => `line ${i + 1}`).join("\n") },
  };
  w.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback: (callback: (event: unknown) => void) => (callbacks.set(++id, callback), id),
    unregisterCallback() {},
    convertFileSrc: (file: string) => file,
    invoke: async (command: string, args: any) => {
      if (command === "plugin:event|listen") {
        listeners.set(args.event, [...(listeners.get(args.event) ?? []), args.handler]);
        return ++id;
      }
      if (command === "note_warnings") {
        w.__asked += 1;
        return {
          kind: "ready",
          value: { indexed_hash: w.__hash, type_name: "project", check: { kind: "checked" }, warnings: w.__warnings, total: w.__warnings.length },
        };
      }
      // For the compare view: the save is refused as stale, and the difference cannot be read.
      if (command === "save_patch" && w.__stale) throw { kind: "stale_hash", path: "x", current_hash: "h9" };
      if (command === "request_external_diff") throw { kind: "io", path: "x", message: "unreadable" };
      if (command === "save_patch") return { path: note, hash: "h0", mtime_ms: 1, bytes: 1 };
      return command in answers ? answers[command] : null;
    },
  };
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  // A hash other than the file's makes the answer one of another version: "(as last saved)".
  w.__warn = (warnings: unknown[], hash = "h0") => {
    w.__warnings = warnings;
    w.__hash = hash;
    for (const handler of listeners.get("index://changed") ?? []) {
      callbacks.get(handler)!({ event: "index://changed", id: handler, payload: { vault_id: "v1", generation: 1 } });
    }
  };
}

async function open(page: Page, width = 1100, height = 700, name?: string): Promise<void> {
  if (name) await page.addInitScript((n) => ((window as any).__name = n), name);
  await page.route(`${ORIGIN}/**`, (route) => {
    const file = path.join(DIST, decodeURIComponent(new URL(route.request().url()).pathname));
    return route.fulfill({ path: fs.existsSync(file) && fs.statSync(file).isFile() ? file : path.join(DIST, "index.html") });
  });
  await page.addInitScript(mock);
  // The line the caret is on, by the DOM's own selection; the last one, once focus has left the editor.
  await page.addInitScript(() => {
    const w = window as any;
    w.__caretLine = (root: any) => {
      const node = root.getSelection().anchorNode as Node | null;
      const line = node && (node instanceof Element ? node : node.parentElement!).closest(".cm-line");
      if (line) w.__line = line;
      return w.__line as Element;
    };
  });
  await page.setViewportSize({ width, height });
  await page.goto(`${ORIGIN}/index.html`);
  await expect(page.locator(".cm-content")).toContainText("line 1");
}

const warn = (page: Page, warnings: unknown[], hash = "h0") =>
  page.evaluate(([w, h]) => (window as any).__warn(w, h), [warnings, hash] as const);
const bar = (page: Page) => page.getByTestId("type-warnings");

/** Where the caret, the scroller and a first line stand. */
const view = (page: Page) =>
  page.evaluate(() => {
    const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
    const scroller = root.querySelector<HTMLElement>(".cm-scroller")!;
    const caret = (window as any).__caretLine(root).getBoundingClientRect();
    const box = scroller.getBoundingClientRect();
    return { caretTop: caret.top, caretBottom: caret.bottom, top: box.top, bottom: box.top + scroller.clientHeight, scrollTop: scroller.scrollTop };
  });

/** Clicks the lowest line that is wholly in view. */
async function caretAtTheFoot(page: Page): Promise<void> {
  const at = await page.evaluate(() => {
    const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
    const scroller = root.querySelector<HTMLElement>(".cm-scroller")!;
    const bottom = scroller.getBoundingClientRect().top + scroller.clientHeight;
    const lines = [...root.querySelectorAll(".cm-line")].map((l) => l.getBoundingClientRect()).filter((r) => r.bottom <= bottom);
    const last = lines[lines.length - 1]!;
    return { x: last.left + 40, y: last.top + last.height / 2 };
  });
  await page.mouse.click(at.x, at.y);
}

test("the caret line at the foot stays in view, in the frame the bar appears in", async ({ page }) => {
  await open(page);
  await caretAtTheFoot(page);
  const before = await view(page);
  // Made after the app's own observer, so it is told after it, in the same frame and before the paint.
  await page.evaluate(() => {
    const w = window as any;
    w.__frames = [];
    new ResizeObserver(() => {
      const slot = document.querySelector(".type-warnings-slot")!;
      const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
      const scroller = root.querySelector<HTMLElement>(".cm-scroller")!;
      const caret = (window as any).__caretLine(root).getBoundingClientRect();
      w.__frames.push({ height: slot.getBoundingClientRect().height, under: caret.bottom - (scroller.getBoundingClientRect().top + scroller.clientHeight) });
    }).observe(document.querySelector(".type-warnings-slot")!);
  });
  await warn(page, WARNINGS);
  await expect(bar(page)).toBeVisible();
  const frames: { height: number; under: number }[] = await page.evaluate(() => (window as any).__frames);
  const appeared = frames.filter((f) => f.height > 0);
  expect(appeared.length).toBeGreaterThan(0);
  expect(before.caretBottom - (before.bottom - appeared[0]!.height), "the bar would have covered the caret line").toBeGreaterThan(0);
  for (const frame of appeared) expect(frame.under, JSON.stringify(frames)).toBeLessThanOrEqual(0.5);
  // Opening the list takes more, and the caret line stays.
  await page.getByTestId("type-warnings-toggle").click();
  await expect.poll(async () => (await view(page)).caretBottom - (await view(page)).bottom).toBeLessThanOrEqual(0.5);
});

test("no text moves when the caret line is well above the foot", async ({ page }) => {
  await open(page);
  await page.locator(".cm-line").nth(2).click();
  const before = await view(page);
  await warn(page, WARNINGS);
  await expect(bar(page)).toBeVisible();
  const after = await view(page);
  expect(after.bottom).toBeLessThan(before.bottom);
  expect([after.scrollTop, after.top, after.caretTop]).toEqual([before.scrollTop, before.top, before.caretTop]);
});

test("the open list is at most eight rows and 40% of the pane, and scrolls inside the bar", async ({ page }) => {
  for (const height of [900, 420, 300]) {
    await page.unrouteAll();
    await open(page, 1100, height);
    await warn(page, many);
    await page.getByTestId("type-warnings-toggle").click();
    const sizes = await page.evaluate(() => {
      const list = document.querySelector(".type-warnings-list")!;
      const rect = (s: string) => document.querySelector(s)!.getBoundingClientRect();
      return {
        list: list.clientHeight, scrolls: list.scrollHeight > list.clientHeight,
        bar: rect(".type-warnings").height, pane: rect(".note-pane").height,
        barBottom: rect(".type-warnings").bottom, paneBottom: rect(".note-pane").bottom,
        button: rect(".type-warnings-toggle").bottom,
      };
    });
    expect(sizes.scrolls, `${height}`).toBe(true);
    expect(sizes.list, `${height}`).toBeLessThanOrEqual(8 * 24 + 0.5);
    expect(sizes.bar, `${height}`).toBeLessThanOrEqual(sizes.pane * 0.4 + 0.5);
    expect(sizes.barBottom, `${height}`).toBeLessThanOrEqual(sizes.paneBottom + 0.5);
    expect(sizes.button, `${height}`).toBeLessThanOrEqual(sizes.paneBottom + 0.5);
  }
});

test("every width: the first field is named whole, the second warning goes first, then the type", async ({ page }) => {
  await open(page);
  await warn(page, WARNINGS);
  await expect(bar(page)).toBeVisible();
  const seen = await page.evaluate(async () => {
    const pane = document.querySelector<HTMLElement>(".note-pane")!;
    const next = () => new Promise((done) => requestAnimationFrame(() => setTimeout(done, 0)));
    pane.style.flex = "none";
    const wrong: string[] = [];
    const levels = new Set<string>();
    let widths = 0;
    for (let px = 200; px <= 1100; px++) {
      pane.style.width = `${px}px`;
      await next();
      widths += 1;
      const line = pane.querySelector<HTMLElement>(".type-warnings-line")!;
      const shown = (s: string) => getComputedStyle(line.querySelector(s)!).display !== "none";
      const first = line.querySelector<HTMLElement>(".tw-first")!;
      const box = pane.querySelector(".type-warnings")!.getBoundingClientRect();
      const f = first.getBoundingClientRect();
      const button = pane.querySelector(".type-warnings-toggle")!.getBoundingClientRect();
      const level = line.dataset.level!;
      levels.add(level);
      if (f.width === 0 || f.left < box.left || f.right > line.getBoundingClientRect().right + 0.5 || first.scrollWidth > first.clientWidth + 1) {
        wrong.push(`${px}: the first warning is cut`);
      }
      if (level !== "2" && line.scrollWidth > line.clientWidth) wrong.push(`${px}: level ${level} overflows`);
      // The name is whole wherever the line has room for it beside the first warning on one line.
      const name = line.querySelector<HTMLElement>(".tw-name")!;
      const cutName = name.scrollWidth > name.clientWidth;
      if (cutName && level !== "2") wrong.push(`${px}: the name is cut before the type went`);
      const used = [...line.children].reduce((sum, child) => sum + child.getBoundingClientRect().width, 0);
      if (cutName && line.clientWidth - used > 2) wrong.push(`${px}: the name is cut with ${line.clientWidth - used}px to spare`);
      if (line.getBoundingClientRect().right > box.right + 0.5) wrong.push(`${px}: the line leaves the bar`);
      if (shown(".tw-second") && !shown(".tw-type")) wrong.push(`${px}: the type went before the second warning`);
      if (shown(".tw-more-one") === shown(".tw-second")) wrong.push(`${px}: the count does not fit what is shown`);
      if (button.width < 24 || button.height < 23.9 || button.right > box.right + 0.5) wrong.push(`${px}: button ${button.width}x${button.height}`);
    }
    pane.style.width = "";
    pane.style.flex = "";
    return { widths, levels: [...levels].sort(), wrong: wrong.slice(0, 10) };
  });
  expect(seen).toEqual({ widths: 901, levels: ["0", "1", "2"], wrong: [] });
});

test("the bar stays in sight below the compare view, and the command works there", async ({ page }) => {
  await open(page);
  await warn(page, WARNINGS);
  await expect(bar(page)).toBeVisible();
  await page.evaluate(() => ((window as any).__stale = true));
  await page.locator(".cm-line").nth(2).click();
  await page.keyboard.press("x");
  await page.getByTestId("blocked-compare").click();
  const compare = page.getByTestId("external-compare");
  await expect(compare).toBeVisible();
  await expect(bar(page)).toBeVisible();
  const [under, over] = [(await bar(page).boundingBox())!, (await compare.boundingBox())!];
  expect(under.y).toBeGreaterThanOrEqual(over.y + over.height - 0.5);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("type warnings");
  await page.keyboard.press("Enter");
  await expect(page.locator(".type-warnings-list li").first()).toBeFocused();
  // Esc closes the list, then gives the keys back to the compare view, never to the note under it.
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(compare).toBeFocused();
});

/** The closed bar at every width: where everything in it stands, and where the mark is. */
const everyWidth = (page: Page) =>
  page.evaluate(async () => {
    const pane = document.querySelector<HTMLElement>(".note-pane")!;
    const next = () => new Promise((done) => requestAnimationFrame(() => setTimeout(done, 0)));
    pane.style.flex = "none";
    const layouts: string[] = [];
    const wrong: string[] = [];
    let drawn = 0;
    let hidden = 0;
    for (let px = 200; px <= 1100; px++) {
      pane.style.width = `${px}px`;
      await next();
      const box = pane.querySelector<HTMLElement>(".type-warnings")!;
      const mark = box.querySelector<HTMLElement>(".type-warnings-mark");
      const parts = [...box.querySelectorAll<HTMLElement>("p, p > span, button")].filter((e) => getComputedStyle(e).display !== "none");
      const at = (r: DOMRect) => [r.x, r.y, r.width, r.height].map((n) => Math.round(n * 10) / 10).join(" ");
      layouts.push(`${px}: ${box.clientHeight}/${box.scrollHeight} ${parts.map((e) => at(e.getBoundingClientRect())).join("; ")}`);
      if (!mark) continue;
      if (!mark.hasAttribute("data-drawn")) {
        hidden += 1;
        continue;
      }
      drawn += 1;
      const m = mark.getBoundingClientRect();
      const b = box.getBoundingClientRect();
      if (m.left < b.left || m.right > b.right + 0.5 || m.bottom > b.bottom + 0.5) wrong.push(`${px}: the mark leaves the bar`);
      const others: DOMRect[] = [];
      const walk = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
      for (let node = walk.nextNode(); node; node = walk.nextNode()) {
        const parent = node.parentElement!;
        if (mark.contains(parent) || !node.textContent!.trim() || getComputedStyle(parent).display === "none") continue;
        const range = document.createRange();
        range.selectNodeContents(node);
        const clip = parent.closest(".tw-name")?.getBoundingClientRect();
        for (const r of range.getClientRects()) others.push(clip ? new DOMRect(r.x, r.y, Math.min(r.right, clip.right) - r.x, r.height) : r);
      }
      const button = box.querySelector("button");
      if (button) others.push(button.getBoundingClientRect());
      if (others.some((r) => r.right > m.left + 0.5 && r.left < m.right - 0.5 && r.bottom > m.top + 2 && r.top < m.bottom - 2)) {
        wrong.push(`${px}: the mark covers something`);
      }
    }
    pane.style.width = "";
    pane.style.flex = "";
    return { layouts, wrong: wrong.slice(0, 10), drawn, hidden };
  });

for (const [name, warnings] of [
  ["several warnings", WARNINGS],
  ["one warning", [missing("a-rather-long-field-name")]],
] as const) {
  test(`(as last saved) takes no room at any width: ${name}`, async ({ page }) => {
    await open(page);
    await warn(page, [...warnings]);
    await expect(bar(page)).toBeVisible();
    const clean = await everyWidth(page);
    await warn(page, [...warnings], "h9");
    await expect(bar(page)).toContainText("(as last saved)");
    const stale = await everyWidth(page);
    expect(stale.layouts).toEqual(clean.layouts);
    expect(stale.wrong).toEqual([]);
    expect(stale.drawn).toBeGreaterThan(0);
    console.log(`${name}: the mark is drawn at ${stale.drawn} widths, hidden at ${stale.hidden}`);
    // The open list always shows it.
    if (warnings.length > 1) {
      await page.getByTestId("type-warnings-toggle").click();
      await expect(page.getByText("(as last saved)")).toBeVisible();
    }
  });
}

test("a short name takes no more than its own width", async ({ page }) => {
  await open(page, 1100, 700, "A.md");
  await warn(page, WARNINGS);
  for (const width of ["", "260px"]) {
    const gap = await page.evaluate(async (w) => {
      const pane = document.querySelector<HTMLElement>(".note-pane")!;
      pane.style.flex = w ? "none" : "";
      pane.style.width = w;
      await new Promise((done) => requestAnimationFrame(() => setTimeout(done, 0)));
      const name = pane.querySelector<HTMLElement>(".tw-name")!;
      const next = [...name.parentElement!.children].slice(1).find((e) => getComputedStyle(e).display !== "none")!;
      const range = document.createRange();
      range.selectNodeContents(name);
      return next.getBoundingClientRect().left - range.getBoundingClientRect().right;
    }, width);
    expect(Math.abs(gap), width || "wide").toBeLessThanOrEqual(1);
  }
});

test("a short window: the closed bar scrolls, by keyboard too, and cuts nothing", async ({ page }) => {
  await open(page, 400, 320);
  await warn(page, [{ kind: "unreadable", field: "a-field-with-a-long-name", reason: "continued" }], "h9");
  await expect(bar(page)).toBeVisible();
  const sizes = () =>
    bar(page).evaluate((box) => ({
      height: box.getBoundingClientRect().height,
      pane: document.querySelector(".note-pane")!.getBoundingClientRect().height,
      client: box.clientHeight,
      content: box.scrollHeight,
      top: box.scrollTop,
      first: box.querySelector("p")!.getBoundingClientRect().top - box.getBoundingClientRect().top,
    }));
  const before = await sizes();
  expect(before.height).toBeLessThanOrEqual(before.pane * 0.4 + 0.5);
  expect(before.content).toBeGreaterThan(before.client);
  expect(before.top).toBe(0);
  expect(before.first).toBeGreaterThanOrEqual(0);
  await expect(bar(page)).toHaveAttribute("tabindex", "0");
  await bar(page).focus();
  await page.keyboard.press("End");
  await expect.poll(async () => (await sizes()).top).toBeGreaterThanOrEqual(before.content - before.client - 1);
  // New words start at the top.
  await warn(page, [{ kind: "unreadable", field: "another-field-with-a-long-name", reason: "continued" }]);
  await expect.poll(async () => (await sizes()).top).toBe(0);
  // Where it all fits, it is no tab stop.
  await page.setViewportSize({ width: 1100, height: 700 });
  await expect(bar(page)).toHaveAttribute("tabindex", "-1");
});

test("typing with the bar open asks nothing and changes nothing in it", async ({ page }) => {
  await open(page);
  await warn(page, WARNINGS);
  await expect(bar(page)).toBeVisible();
  await page.locator(".cm-line").nth(2).click();
  // The first edit after a save puts "(as last saved)" there, after the paint; the keys after it change nothing.
  await page.keyboard.press("a");
  await expect(bar(page)).toContainText("(as last saved)");
  const before = await page.evaluate(() => {
    const w = window as any;
    w.__mutations = 0;
    new MutationObserver((list) => (w.__mutations += list.length)).observe(document.querySelector(".type-warnings-slot")!, {
      subtree: true, childList: true, characterData: true, attributes: true,
    });
    return w.__asked;
  });
  await page.keyboard.type("twenty characters ok");
  expect(await page.evaluate(() => [(window as any).__asked, (window as any).__mutations])).toEqual([before, 0]);
});
