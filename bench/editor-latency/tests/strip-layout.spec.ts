// The status strip when crowded (task #410; index-state-copy.md, "The strip when crowded", Acceptance cases
// 1, 3, 4, 5 and 7; NFR-USE-01, FR-VLT-12, FR-BIN-05). A correctness check, not a budget: jsdom lays nothing
// out, so the built bundle (crates/serat-app/webview) is looked at in Chromium against a mocked backend.
// It says nothing of WebKitGTK or WebView2.
import { test, expect, type Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DIST = path.join(path.dirname(fileURLToPath(import.meta.url)), "../../../crates/serat-app/webview");
const ORIGIN = "http://serat.test";

/** `all`: every fact of the acceptance's "All of today's facts". `notsaved`: the same, the write failing on
 * I/O. `clean`: index ready and the theme. */
type Scenario = "all" | "notsaved" | "clean";

/** Runs in the page before the bundle: the backend, as far as the strip needs it. */
function mock(scenario: Scenario): void {
  const w = window as any;
  const facts = scenario !== "clean";
  // "Updated externally" leaves after 3 s; it stays here, so that it is there to be measured.
  const later = w.setTimeout;
  w.setTimeout = (f: () => void, ms: number, ...args: unknown[]) => later(f, ms === 3000 ? 1e8 : ms, ...args);
  w.__SERAT_BOOT__ = {
    vault: "/demo/vault",
    vault_id: "v1",
    open: facts ? "Note.md" : null,
    settings_problems: facts
      ? [
          { key: "ui.theme", found: '"purple"', replaced_with: "system" },
          { key: "editor.font_size", found: '"huge"', replaced_with: "14" },
        ]
      : [],
  };
  const status = { vault_id: "v1", state: { kind: "ready", note_count: 12 } };
  if (facts) {
    Object.assign(status, { refused_names: 3, not_local: 2, extraction: { state: "off", reason: "confinement_unavailable" } });
  }
  const long = "a-single-unbroken-file-name-".repeat(5);
  const answers: Record<string, unknown> = {
    index_status: status,
    refused_names: [1, 2, 3].map((i) => ({ path: `Notes/${long}${i}: next.md`, reason: "contains a `:`" })),
    not_local_list: {
      kind: "ready",
      value: { total: 4, entries: [1, 2, 3, 4].map((i) => ({ path: `Projects/${long}${i}.pdf`, size: 123456789, kind: "pdf" })) },
    },
    read_file: { path: "Note.md", hash: "h0", text: Array.from({ length: 80 }, (_, i) => `line ${i + 1}\n`).join("") },
    mark_first_paint: 12.5,
    mark_vault_usable: 20,
    resolve_links: [],
  };
  let id = 0;
  const callbacks = new Map<number, (event: unknown) => void>();
  const listeners = new Map<string, number[]>();
  w.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback: (callback: (event: unknown) => void) => {
      callbacks.set(++id, callback);
      return id;
    },
    unregisterCallback() {},
    convertFileSrc: (file: string) => file,
    invoke: async (command: string, args: { event: string; handler: number }) => {
      if (command === "plugin:event|listen") {
        listeners.set(args.event, [...(listeners.get(args.event) ?? []), args.handler]);
        return ++id;
      }
      if (command === "save_patch" || command === "write_file") {
        // A long system message: the not-saved panel then needs more than a short window has.
        throw scenario === "notsaved"
          ? { kind: "io", path: "Note.md", message: "Permission denied (os error 13). ".repeat(60) }
          : { kind: "stale_hash", path: "Note.md", current_hash: "h9" };
      }
      if (command === "request_external_diff") throw { kind: "io", path: "Note.md", message: "unreadable" };
      return command in answers ? answers[command] : null;
    },
  };
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  w.__emit = (event: string, payload: unknown) =>
    (listeners.get(event) ?? []).forEach((handler) => callbacks.get(handler)!({ event, id: handler, payload }));
}

const LONG_MESSAGE = `link: ${"a/very/long/path/".repeat(30)}end.md`;
const setMessage = (page: Page, text: string) =>
  page.evaluate((message) => {
    (document.querySelector("#app") as any).__vue_app__.config.globalProperties.$pinia._s.get("vault").setMark(message);
  }, text);

/** Two animation frames: layout, and the ResizeObserver that places an open panel, have run. */
const settled = (page: Page) => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));

async function resize(page: Page, width: number, height = 720): Promise<void> {
  await page.setViewportSize({ width, height });
  await settled(page);
}

async function open(page: Page, scenario: Scenario, width: number): Promise<void> {
  await page.route(`${ORIGIN}/**`, (route) => {
    const file = path.join(DIST, decodeURIComponent(new URL(route.request().url()).pathname));
    return route.fulfill({ path: fs.existsSync(file) && fs.statSync(file).isFile() ? file : path.join(DIST, "index.html") });
  });
  await page.addInitScript(mock, scenario);
  await page.setViewportSize({ width, height: 720 });
  await page.goto(`${ORIGIN}/index.html`);
  await expect(page.getByTestId("index-state")).toHaveAttribute("title", /usable/);
  if (scenario === "clean") return;

  const editor = page.locator(".cm-content");
  await expect(editor).toContainText("line 1");
  await editor.focus();
  await page.keyboard.press("x");
  if (scenario === "all") {
    // A change on disk away from the typing, merged while the buffer is dirty: "Updated externally".
    await page.evaluate(() => {
      const at = { line: 60, col: 0 };
      (window as any).__emit("note://external-change", {
        kind: "changed", vault_id: "v1", path: "Note.md", base_hash: "h0", new_hash: "h1", whole: false,
        edits: [{ from: at, to: at, insert: "outside " }],
      });
    });
    await expect(page.getByTestId("updated-externally")).toBeVisible();
    await expect(page.getByTestId("save-blocked")).toBeVisible(); // after the autosave is refused
  } else {
    await expect(page.getByTestId("save-failure-toggle")).toBeVisible();
  }
  await setMessage(page, LONG_MESSAGE);
  await settled(page);
}

/** What the strip holds, and what is wrong with it: a fact that cannot be seen, a button under 24px, outside
 * the window or not what a click at its centre hits, two facts that overlap, a page that scrolls sideways. */
const strip = (page: Page) =>
  page.evaluate(() => {
    const bar = document.querySelector(".statusbar")!;
    const box = (e: Element) => e.getBoundingClientRect();
    const own = (e: Element) => !e.closest(".strip-panel");
    const name = (e: Element) => (e as HTMLElement).dataset.testid ?? e.classList[0];
    const seen = (e: Element) =>
      e.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) && box(e).width > 0 && box(e).height > 0;
    const buttons = Array.from(bar.querySelectorAll("button")).filter(own);
    const facts = Array.from(
      bar.querySelectorAll(
        ".index, .extraction-toggle, .refused-count, .not-local-count, .settings-line, .settings-dismiss," +
          ".updated-externally, .save-blocked, .save-failure, .marks, .theme-switch",
      ),
    ).filter(own);
    const wrong: string[] = [];
    for (const fact of facts) if (!seen(fact)) wrong.push(`${name(fact)} cannot be seen`);
    for (const button of buttons) {
      const r = box(button);
      const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      if (r.width < 23.9 || r.height < 23.9) wrong.push(`${name(button)} is ${r.width}x${r.height}`);
      if (r.left < 0 || r.right > innerWidth || r.bottom > innerHeight) wrong.push(`${name(button)} is outside`);
      if (!(hit && button.contains(hit))) wrong.push(`${name(button)} is covered`);
    }
    facts.forEach((a, i) =>
      facts.slice(i + 1).forEach((b) => {
        const x = Math.min(box(a).right, box(b).right) - Math.max(box(a).left, box(b).left);
        const y = Math.min(box(a).bottom, box(b).bottom) - Math.max(box(a).top, box(b).top);
        if (x > 0.5 && y > 0.5) wrong.push(`${name(a)} overlaps ${name(b)}`);
      }),
    );
    if (document.documentElement.scrollWidth > innerWidth) wrong.push("the page scrolls sideways");
    // Lines are 6px apart around 18px of text: their centres are 24px from one to the next.
    const centres = facts.map((e) => (box(e).top + box(e).bottom) / 2).sort((a, b) => a - b);
    const lines = centres.filter((c, i) => i === 0 || c - centres[i - 1] > 4);
    lines.slice(1).forEach((c, i) => {
      if (c - lines[i] > 25) wrong.push(`${c - lines[i]}px from one line to the next`);
    });
    return {
      height: box(bar).height,
      lines: lines.length,
      facts: facts.map(name),
      buttons: buttons.filter(seen).map(name),
      indexWidth: box(bar.querySelector(".index")!).width,
      messagesWidth: box(bar.querySelector(".marks")!).width,
      wrong,
    };
  });

/** What is wrong with an open panel's place: its top at least 8px down, 6px above the strip, 8px inside the
 * window's sides, or below the compact width spanning it; at 1280, at its button's left edge; in front of
 * everything at its centre; its own text never wider than it. */
const inside = (page: Page, panel: string, button: string) =>
  page.getByTestId(panel).evaluate((element, button) => {
    const r = element.getBoundingClientRect();
    const gap = document.querySelector(".statusbar")!.getBoundingClientRect().top - r.bottom;
    const wrong: string[] = [];
    if (!r.height) wrong.push("not shown");
    if (r.top < 7.9) wrong.push(`top at ${r.top}`);
    if (Math.abs(gap - 6) > 0.6) wrong.push(`${gap}px above the strip`);
    if (innerWidth < 720 ? r.left !== 0 || Math.abs(r.right - innerWidth) > 1 : r.left < 7.9 || r.right > innerWidth - 7.9) {
      wrong.push(`from ${r.left} to ${r.right} in ${innerWidth}px`);
    }
    const at = document.querySelector(`[data-testid="${button}"]`)!.getBoundingClientRect().left;
    if (innerWidth === 1280 && Math.abs(r.left - Math.max(8, Math.min(at, innerWidth - 8 - r.width))) > 0.6) {
      wrong.push(`at ${r.left}, its button at ${at}`);
    }
    const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    if (!(hit && element.contains(hit))) wrong.push("covered at its centre");
    if (element.scrollWidth > element.clientWidth + 1) wrong.push("scrolls sideways");
    return wrong;
  }, button);

/** What a short window must not show until the panel is scrolled: without this, shorter mock data or a smaller
 * font would leave the scrolling unasked. The extraction and settings panels fit at 640x260. */
const BELOW_THE_FOLD = [".refused-row", ".not-local-row button", '[data-testid="save-failure-system"]'];

/** Turns the wheel over an open panel, as a user would, until the end of `item` is inside it and clickable. */
async function scrollsTo(page: Page, panel: string, item: string): Promise<void> {
  const box = (await page.getByTestId(panel).boundingBox())!;
  const last = page.getByTestId(panel).locator(item).last();
  const inView = () =>
    last.evaluate((element) => {
      const r = element.getBoundingClientRect();
      const around = element.closest(".strip-panel")!.getBoundingClientRect();
      const hit = document.elementFromPoint(r.left + r.width / 2, r.bottom - 3);
      return r.bottom <= around.bottom + 0.5 && r.bottom > around.top && !!hit && element.contains(hit);
    });
  if (BELOW_THE_FOLD.includes(item)) {
    expect(await inView(), `${panel}: ${item} starts out of view`).toBe(false);
  }
  let turn = 0;
  await expect
    .poll(
      async () => {
        // At several heights: a list inside the panel scrolls first, then the panel itself.
        await page.mouse.move(box.x + box.width / 2, box.y + box.height * [0.6, 0.9, 0.15][turn++ % 3]);
        await page.mouse.wheel(0, 2000);
        await settled(page);
        return inView();
      },
      { message: `${panel}: ${item} can be scrolled to`, timeout: 4000 },
    )
    .toBe(true);
}

/** Button, panel, and what is last in the panel. */
const PANELS = [
  ["extraction-toggle", "extraction-panel", [".extraction-dismiss"]],
  ["refused-names", "refused-panel", [".refused-row", ".refused-foot"]],
  ["not-local-count", "not-local-panel", [".not-local-row button"]],
  ["settings-problems", "settings-panel", ["p"]],
] as const;

// #411 (the "Not built" rule in editor.md) takes `save-failure-toggle` out of the `all` scenario.
const BUTTONS = [
  "extraction-toggle",
  "refused-names",
  "not-local-count",
  "settings-problems",
  "settings-dismiss",
  "blocked-compare",
  "save-failure-toggle",
  "theme-switch",
];

const EVERY_FACT = [
  "index-state",
  "extraction-toggle",
  "refused-names",
  "not-local-count",
  "settings-problems",
  "settings-dismiss",
  "updated-externally",
  "save-blocked",
  "marks",
  "theme-switch",
];

test("cases 1, 3 and 5: every fact usable at each width, and a message never changes the height", async ({ page }) => {
  await open(page, "all", 1280);
  for (const width of [1280, 960, 720, 640, 400]) {
    await resize(page, width);
    const now = await strip(page);
    expect(now.facts, `case 1 at ${width}: the facts`).toEqual(expect.arrayContaining(EVERY_FACT));
    expect(now.buttons, `case 1 at ${width}: the buttons`).toEqual(BUTTONS);
    expect(now.wrong, `case 1 at ${width}`).toEqual([]);
  }

  // The least widths of the ruling, with an index text long enough to be cut: 14em, and 12em for the messages.
  const short = await page.getByTestId("index-state").textContent();
  const setIndexText = (text: string) =>
    page.evaluate((value) => {
      (document.querySelector("#app") as any).__vue_app__.config.globalProperties.$pinia._s.get("vault").indexStatusText = value;
    }, text);
  await setIndexText("Another Serat session is using this vault's index — search will start when it's free");
  for (let width = 1280; width >= 400; width -= 40) {
    await resize(page, width);
    const now = await strip(page);
    expect(now.indexWidth, `index state at ${width}`).toBeGreaterThanOrEqual(167.5);
    expect(now.messagesWidth, `messages at ${width}`).toBeGreaterThanOrEqual(143.5);
    expect(now.wrong, `with a long index text at ${width}`).toEqual([]);
  }
  await setIndexText(short!);

  await resize(page, 720);
  const extraction = (await page.getByTestId("extraction-toggle").boundingBox())!;
  expect(extraction.width, "case 3: the extraction button is at least 10em").toBeGreaterThanOrEqual(120);
  await page.getByTestId("settings-problems").click();
  const settings = (await page.getByTestId("settings-panel").boundingBox())!;
  expect(settings.x + settings.width, "case 3: the settings panel's right edge").toBeLessThanOrEqual(712);
  await page.keyboard.press("Escape");

  for (const width of [720, 640]) {
    await resize(page, width);
    const heights: number[] = [];
    for (const message of [LONG_MESSAGE, "saved 3 bytes", "", LONG_MESSAGE, ""]) {
      await setMessage(page, message);
      await settled(page);
      heights.push((await strip(page)).height);
    }
    expect(new Set(heights).size, `case 5 at ${width}: ${heights.join()}`).toBe(1);
  }
});

test("case 4: with nothing to say the strip is one line of 30px", async ({ page }) => {
  await open(page, "clean", 1280);
  const now = await strip(page);
  expect(now.buttons).toEqual(["theme-switch"]);
  expect(now.wrong).toEqual([]);
  expect(now.lines).toBe(1);
  expect(Math.abs(now.height - 30)).toBeLessThan(0.6);
});

test("case 7: an open panel stays inside the window as it narrows and widens, and nothing is announced", async ({ page }) => {
  await open(page, "all", 1280);
  const announced = () =>
    page.locator('[role="status"], [aria-live]').evaluateAll((nodes) => nodes.map((node) => node.textContent!.trim()));
  for (const [button, panel] of PANELS) {
    await resize(page, 1280);
    await page.getByTestId(button).click();
    await expect.poll(() => inside(page, panel, button), { message: `${panel} opened at 1280` }).toEqual([]);
    const before = await announced();
    for (const width of [1100, 960, 800, 720, 719, 640, 720, 900, 1280]) {
      await resize(page, width);
      await expect.poll(() => inside(page, panel, button), { message: `${panel} at ${width}` }).toEqual([]);
      expect(await announced(), `live text with ${panel} at ${width}`).toEqual(before);
    }
    await page.keyboard.press("Escape");
    await expect(page.getByTestId(panel)).toBeHidden();
  }
});

// A short window is where the room above the strip, and not a panel's own cap, decides its height.
for (const [scenario, panels] of [
  ["all", PANELS],
  ["notsaved", [["save-failure-toggle", "save-failure-panel", ['[data-testid="save-failure-system"]']]]],
] as const) {
  test(`a short window, 640x260: every panel stays inside it and scrolls to its end (${scenario})`, async ({ page }) => {
    await open(page, scenario, 640);
    await resize(page, 640, 260);
    for (const [button, panel, last] of panels) {
      await page.getByTestId(button).click();
      await expect.poll(() => inside(page, panel, button), { message: panel }).toEqual([]);
      for (const item of last) await scrollsTo(page, panel, item);
      await page.keyboard.press("Escape");
      await expect(page.getByTestId(panel)).toBeHidden();
    }
  });
}
