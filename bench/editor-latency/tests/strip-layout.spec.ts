// The status strip when crowded (task #410; index-state-copy.md, "The strip when crowded", Acceptance cases
// 1, 3, 4, 5 and 7; NFR-USE-01, FR-VLT-12, FR-BIN-05), and in the same small windows the collapsed side panes
// (#412, FR-NAV-04) and the panels that scroll by keyboard (#417). A correctness check, not a budget: jsdom lays nothing
// out, so the built bundle (crates/serat-app/webview) is looked at in Chromium against a mocked backend.
// It says nothing of WebKitGTK or WebView2.
import { test, expect, type Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DIST = path.join(path.dirname(fileURLToPath(import.meta.url)), "../../../crates/serat-app/webview");
const ORIGIN = "http://serat.test";

/** `all`: every fact of the acceptance's "All of today's facts". `paged`: the same, with more online-only files
 * than one page holds. `notsaved`: the same, the write failing on
 * I/O. `clean`: index ready and the theme. `off`: `all` with the index unavailable (#394). `unread`: `all` with notes
 * Serat could not read as well (#402); `query`: a note with a query result; `rows`: files in the tree. `bom`: a note
 * that starts with a byte order mark, whose saves succeed (#428). `hang`: a save that never returns (#441).
 * `tables`: a note with a table at its top and one far below (#398). `hint`: the same with a web link in the far
 * one, whose saves succeed. `ime`: a short table between two lines; saves succeed (#460). */
type Scenario =
  | "all" | "paged" | "notsaved" | "clean" | "off" | "unread" | "query" | "rows" | "bom" | "hang" | "tables" | "hint" | "ime";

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
          // `notsaved` has a value long enough for the settings panel to overflow a short window.
          { key: "ui.theme", found: scenario === "notsaved" ? '"purple" '.repeat(60) : '"purple"', replaced_with: "system" },
          { key: "editor.font_size", found: '"huge"', replaced_with: "14" },
        ]
      : [],
  };
  const status = { vault_id: "v1", state: { kind: "ready", note_count: 12 } };
  if (scenario === "off") {
    // A long message: the panel then needs more than a short window has.
    status.state = { kind: "unavailable", message: "cannot open the index: access is denied. ".repeat(12), path: "p" } as never;
  }
  if (facts) {
    Object.assign(status, { refused_names: 3, not_local: 2, extraction: { state: "off", reason: "confinement_unavailable" } });
  }
  if (scenario === "unread") Object.assign(status, { unread_notes: 3 });
  w.__status = status;
  const long = "a-single-unbroken-file-name-".repeat(5);
  const answers: Record<string, unknown> = {
    index_status: status,
    refused_names: [1, 2, 3, 4, 5, 6, 7, 8].map((i) => ({ path: `Notes/${long}${i}: next.md`, reason: "contains a `:`" })),
    unread_notes_list: {
      kind: "ready",
      value: {
        total: 3,
        entries: ["parser_failed", "not_utf8", "not_readable"].map((reason, i) => ({ path: `Unread/${long}${i}.md`, reason })),
      },
    },
    not_local_list: {
      kind: "ready",
      value: { total: scenario === "paged" ? 1200 : 12, entries: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].map((i) => ({ path: `Projects/${long}${i}.pdf`, size: 123456789, kind: "pdf" })) },
    },
    read_file: { path: "Note.md", hash: "h0", text: Array.from({ length: 80 }, (_, i) => `line ${i + 1}\n`).join("") },
    // Only the `query` scenario's note has a block that asks this.
    query: {
      columns: [{ name: "title", kind: "text" }, { name: "owner", kind: "any" }],
      rows: [0, 1, 2].map((i) => ({
        source: { path: `bench/Note ${i}.md`, patchable: true }, task_id: null, group: null, date: null,
        cells: [{ value: `Note ${i}`, anchor: null }, { value: `Person ${i}`, anchor: null }],
      })),
      view: { kind: "table", grouped: false, dated: false },
      truncated: false,
      warnings: [],
    },
    search: { kind: "ready", value: { kind: "hits", items: [] } },
    mark_first_paint: 12.5,
    mark_vault_usable: 20,
    resolve_links: [],
  };
  if (scenario === "query") {
    Object.assign(answers.read_file as object, { text: 'line 1\n\n```sq\ntable owner from "bench"\n```\n\nline 2\n' });
  }
  if (scenario === "bom") Object.assign(answers.read_file as object, { text: "\uFEFF# Title\n\nbody\n" });
  if (scenario === "tables" || scenario === "hint") {
    const table = (cell: string) => `| a | b |\n| - | - |\n| ${cell} | y |\n`;
    const filler = Array.from({ length: 300 }, (_, i) => `line ${i}\n`).join("\n");
    Object.assign(answers.read_file as object, { text: `first\n\n${table("near")}\n${filler}\n${table(scenario === "hint" ? "[w](https://hint.example/)" : "far")}\nafter\n` });
  }
  if (scenario === "ime") {
    Object.assign(answers.read_file as object, { text: "first line\n\n| a | b |\n| - | - |\n| x | y |\n\nlast line\n" });
  }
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
      // `rows`: files in the tree: two notes, a picture, and a note that is online only.
      if (command === "open_tree" && scenario === "rows") {
        const send = (message: unknown) => (args as any).onMessage.onmessage(message);
        setTimeout(() => {
          const entry = (name: string, kind = "note") => ({ name, kind, sidecar: false });
          send({ kind: "listing", dir: "", entries: [entry("Far.md"), entry("Note.md"), entry("Other.md"), entry("pic.png", "asset")] });
          send({ kind: "complete", entries: 4, source: "walk" });
        });
        return null;
      }
      if (scenario === "rows" && command === "read_file" && (args as any).args.path === "Far.md") throw { kind: "not_local", path: "Far.md", size: 120 };
      if (scenario === "rows" && command === "hydrate") return new Promise(() => {});
      if ((scenario === "bom" || scenario === "hint" || scenario === "ime") && command === "save_patch") {
        const saves = (w.__saves ||= []) as unknown[];
        saves.push((args as any).args);
        return { path: "Note.md", hash: `s${saves.length}`, mtime_ms: 0, bytes: 0 };
      }
      if (scenario === "hang" && command === "save_patch") return new Promise(() => {});
      if (command === "save_patch" || command === "write_file") {
        // A long system message: the not-saved panel then needs more than a short window has.
        throw scenario === "notsaved"
          ? { kind: "io", path: "Note.md", message: "Permission denied (os error 13). ".repeat(60) }
          : { kind: "stale_hash", path: "Note.md", current_hash: "h9" };
      }
      if (command === "rebase_buffer") throw { kind: "io", path: "Note.md", message: "unreadable" };
      if (command === "request_external_diff") throw { kind: "io", path: "Note.md", message: "unreadable" };
      return command in answers ? answers[command] : null;
    },
  };
  w.__disk = (hash: string, text: string) => Object.assign(answers.read_file as object, { hash, text });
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

async function serve(page: Page, scenario: Scenario, width: number): Promise<void> {
  await page.route(`${ORIGIN}/**`, (route) => {
    const file = path.join(DIST, decodeURIComponent(new URL(route.request().url()).pathname));
    return route.fulfill({ path: fs.existsSync(file) && fs.statSync(file).isFile() ? file : path.join(DIST, "index.html") });
  });
  await page.addInitScript(mock, scenario);
  await page.setViewportSize({ width, height: 720 });
  await page.goto(`${ORIGIN}/index.html`);
}

async function open(page: Page, scenario: Scenario, width: number): Promise<void> {
  await serve(page, scenario, width);
  await expect(page.getByTestId(scenario === "off" ? "index-off-toggle" : "index-state")).toHaveAttribute("title", /usable/);
  if (scenario === "clean") return;

  const editor = page.locator(".cm-content");
  await expect(editor).toContainText("line 1");
  await editor.focus();
  await page.keyboard.press("x");
  if (scenario !== "notsaved" && scenario !== "query") {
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
    // `query` refuses its save as changed on disk and cannot compare; `notsaved` cannot write at all.
    await expect(page.getByTestId(scenario === "query" ? "save-blocked" : "save-failure-toggle")).toBeVisible();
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
    // Below the compact width the strip's `Try again` is not shown (#394): the panel's is the one to press.
    const own = (e: Element) =>
      !e.closest(".strip-panel") && !(innerWidth < 720 && e.classList.contains("index-off-strip-retry"));
    const name = (e: Element) => (e as HTMLElement).dataset.testid ?? e.classList[0];
    const seen = (e: Element) =>
      e.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) && box(e).width > 0 && box(e).height > 0;
    const buttons = Array.from(bar.querySelectorAll("button")).filter(own);
    const facts = Array.from(
      bar.querySelectorAll(
        ".index, .index-off-toggle, .index-off-strip-retry, .extraction-toggle, .refused-count, .not-local-count, .settings-line, .settings-dismiss," +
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
      indexWidth: box(bar.querySelector(".index, .index-off-toggle")!).width,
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

// No `save-failure-toggle`: a save refused for a changed file has one line, the one with *Compare* (#411).
const BUTTONS = [
  "extraction-toggle",
  "refused-names",
  "not-local-count",
  "settings-problems",
  "settings-dismiss",
  "blocked-compare",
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

// components.md, "The two list panels in a short window" (#407; NFR-USE-01, FR-VLT-12): at 520px and lower the
// panel is the only scroller and its heading row stays.
const LIST_PANELS = [
  { button: "refused-names", panel: "refused-panel", head: ".refused-head", list: ".refused-list", close: "refused-close",
    end: ".refused-foot", rowButtons: 0 },
  { button: "not-local-count", panel: "not-local-panel", head: ".not-local-head", list: ".not-local-rows", close: "not-local-close",
    end: ".not-local-row button", rowButtons: 12 },
] as const;
type ListPanel = (typeof LIST_PANELS)[number];

/** Heights for a failure message, and for the log: a CI failure then explains itself. */
const geometry = (page: Page, p: ListPanel) =>
  page.getByTestId(p.panel).evaluate(
    (panel, { head, list }) => {
      const rows = panel.querySelector(list)!;
      const under = panel.getBoundingClientRect().bottom - 1 - panel.querySelector(head)!.getBoundingClientRect().bottom;
      return {
        strip: document.querySelector(".statusbar")!.getBoundingClientRect().height,
        panel: panel.clientHeight,
        panelContent: panel.scrollHeight,
        list: rows.clientHeight,
        listContent: rows.scrollHeight,
        under,
      };
    },
    { head: p.head, list: p.list },
  );

/** Whether the end of the last `item` of the panel is inside it and is what a click there hits. */
const endInView = (page: Page, panel: string, item: string) =>
  page.getByTestId(panel).locator(item).last().evaluate((element) => {
    const r = element.getBoundingClientRect();
    const around = element.closest(".strip-panel")!.getBoundingClientRect();
    const hit = document.elementFromPoint(r.left + r.width / 2, r.bottom - 3);
    return r.bottom <= around.bottom + 0.5 && r.bottom > around.top && !!hit && element.contains(hit);
  });

/** What is wrong with the heading row where the panel is scrolled to now. */
const heading = (page: Page, p: ListPanel) =>
  page.getByTestId(p.panel).evaluate(
    (panel, { head, close }) => {
      const around = panel.getBoundingClientRect();
      const row = panel.querySelector(head)!;
      const button = panel.querySelector(`[data-testid="${close}"]`)!;
      const wrong: string[] = [];
      for (const [name, element] of [["the heading row", row], ["Close", button]] as const) {
        const r = element.getBoundingClientRect();
        if (r.top < around.top - 0.5 || r.bottom > around.bottom + 0.5) wrong.push(`${name} is not wholly in view`);
      }
      const r = button.getBoundingClientRect();
      const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      if (!(hit && button.contains(hit))) wrong.push("Close is covered");
      // Nothing shows above the row, beside it or through it.
      const middle = (row.getBoundingClientRect().top + row.getBoundingClientRect().bottom) / 2;
      for (const [side, x] of [["left", around.left + 5], ["right", around.right - 5]] as const) {
        const beside = document.elementFromPoint(x, middle);
        if (!(beside && row.contains(beside))) wrong.push(`something shows ${side} of the heading row`);
      }
      const above = document.elementFromPoint(around.left + around.width / 2, around.top + 3);
      if (!(above && row.contains(above))) wrong.push("something shows above the heading row");
      const ground = getComputedStyle(row).backgroundColor;
      // Chromium writes an opaque colour as rgb(), and one with any transparency as rgba().
      if (!ground.startsWith("rgb(")) wrong.push(`the heading row's background is not opaque: ${ground}`);
      for (let e: Element | null = row; e; e = e.parentElement) {
        if (getComputedStyle(e).opacity !== "1") wrong.push(`${e.className} is see-through`);
      }
      return wrong;
    },
    { head: p.head, close: p.close },
  );

/** To the top or the end, again after layout: a row that was skipped may grow once it is near. */
async function scrollPanel(page: Page, panel: string, to: "top" | "end"): Promise<void> {
  for (let turn = 0; turn < 3; turn++) {
    await page.getByTestId(panel).evaluate((element, to) => (element.scrollTop = to === "top" ? 0 : element.scrollHeight), to);
    await settled(page);
  }
}

/** The panel's stops in order: Close, the list, each row's button, and the pager's when there is one. */
const tabStops = (p: ListPanel, rows: number, pager: string[] = []) => [
  "close",
  "list",
  ...Array.from({ length: rows }, (_, i) => `row ${i}`),
  ...pager,
];

/** Presses `key` once for each expected stop, so that a wrong order fails at once and says where focus went. */
async function tabThrough(page: Page, p: ListPanel, key: string, stops: string[], sizes: string): Promise<void> {
  for (const [i, stop] of stops.entries()) {
    await page.keyboard.press(key);
    await settled(page);
    // Asked of the document, not of the panel: focus leaving it closes it, and there is nothing to wait for.
    const now = await page.evaluate(
      ({ panel, head, list, close }) => {
        const element = document.activeElement as HTMLElement;
        const around = element.closest<HTMLElement>(`[data-testid="${panel}"]`);
        if (!around) return { at: "outside the panel", wrong: "" };
        if (element === around) return { at: "the panel", wrong: "" };
        if (element.dataset.testid === close) return { at: "close", wrong: "" };
        if (element.matches(list)) return { at: "list", wrong: "" };
        const row = Array.from(around.querySelectorAll(`${list} button`)).indexOf(element);
        const r = element.getBoundingClientRect();
        const top = around.querySelector(head)!.getBoundingClientRect().bottom;
        const bottom = around.getBoundingClientRect().bottom;
        const out = r.top < top - 0.5 || r.bottom > bottom + 0.5;
        return {
          at: row >= 0 ? `row ${row}` : (element.dataset.testid ?? element.tagName),
          wrong: out ? `from ${r.top} to ${r.bottom}, room ${top} to ${bottom}` : "",
        };
      },
      { panel: p.panel, head: p.head, list: p.list, close: p.close },
    );
    expect(now, `${key}, stop ${i + 1} of ${stops.length}; ${sizes}`).toEqual({ at: stop, wrong: "" });
  }
}

async function openListPanel(page: Page, p: ListPanel): Promise<void> {
  await page.getByTestId(p.button).click();
  await expect.poll(() => inside(page, p.panel, p.button), { message: p.panel }).toEqual([]);
  await expect(page.getByTestId(p.panel).locator(p.list)).toBeVisible();
  // The rows are `content-visibility: auto`: until the frame after they arrive they are only their padding and
  // border (9px for an online-only row), and a list measured then is shorter than it is.
  const first = page.getByTestId(p.panel).locator(`${p.list} > li`).first();
  await expect.poll(async () => (await first.boundingBox())!.height, { message: `${p.panel}: rows drawn` }).toBeGreaterThan(20);
  await settled(page);
}

async function closeListPanel(page: Page, p: ListPanel): Promise<void> {
  await page.keyboard.press("Escape");
  await expect(page.getByTestId(p.panel)).toBeHidden();
}

/** Width, height, and whether 66px must show under the heading row (not below the floor of 400x320). */
for (const [width, height, floor] of [
  [640, 260, true],
  [400, 320, true],
  [640, 220, false],
] as const) {
  test(`a short window, ${width}x${height}: the list panels have one scroller under a heading that stays`, async ({ page }) => {
    await open(page, "all", width);
    await resize(page, width, height);
    for (const p of LIST_PANELS) {
      await openListPanel(page, p);
      const g = await geometry(page, p);
      const sizes = `${p.panel} at ${width}x${height}: ${JSON.stringify(g)}`;
      console.log(sizes);
      expect(g.listContent, `the list scrolls by itself; ${sizes}`).toBe(g.list);
      if (floor) expect(g.under, `under the heading row; ${sizes}`).toBeGreaterThanOrEqual(66);
      for (const to of ["top", "end"] as const) {
        await scrollPanel(page, p.panel, to);
        expect(await heading(page, p), `scrolled to the ${to}; ${sizes}`).toEqual([]);
      }
      await closeListPanel(page, p);
    }
  });

  test(`a short window, ${width}x${height}: the list panels are worked with the keys`, async ({ page }) => {
    await open(page, "all", width);
    await resize(page, width, height);
    for (const p of LIST_PANELS) {
      // End, with the panel focused as it is on opening.
      await openListPanel(page, p);
      const sizes = `${p.panel} at ${width}x${height}: ${JSON.stringify(await geometry(page, p))}`;
      await expect(page.getByTestId(p.panel)).toBeFocused();
      expect(await endInView(page, p.panel, p.end), `starts out of view; ${sizes}`).toBe(false);
      await page.keyboard.press("End");
      await expect.poll(() => endInView(page, p.panel, p.end), { message: `End; ${sizes}` }).toBe(true);
      await closeListPanel(page, p);

      // Tab through, and back: going back is where a button would come to lie under the heading row.
      await openListPanel(page, p);
      const stops = tabStops(p, p.rowButtons);
      await tabThrough(page, p, "Tab", stops, sizes);
      await tabThrough(page, p, "Shift+Tab", stops.slice(0, -1).reverse(), sizes);

      // An arrow key, with the list focused, scrolls the panel.
      await page.getByTestId(p.panel).locator(p.list).focus();
      await scrollPanel(page, p.panel, "top");
      await page.keyboard.press("ArrowDown");
      await expect
        .poll(() => page.getByTestId(p.panel).evaluate((e) => e.scrollTop), { message: `ArrowDown on the list; ${sizes}` })
        .toBeGreaterThan(0);
      await closeListPanel(page, p);
    }
  });
}

test("a tall window, 1280x720: the list panels are as built, only the list scrolls", async ({ page }) => {
  await open(page, "all", 1280);
  for (const p of LIST_PANELS) {
    await openListPanel(page, p);
    const g = await geometry(page, p);
    const sizes = `${p.panel}: ${JSON.stringify(g)}`;
    expect(g.listContent, `the list scrolls; ${sizes}`).toBeGreaterThan(g.list);
    expect(g.list, `the list is not squashed; ${sizes}`).toBeGreaterThan(100);
    expect(g.panelContent, `the panel does not; ${sizes}`).toBeLessThanOrEqual(g.panel);
    const still = [p.head, `[data-testid="${p.panel.replace("-panel", "")}-sentence"]`];
    if (p.panel === "refused-panel") still.push(".refused-foot");
    for (const item of still) {
      expect(await endInView(page, p.panel, item), `${item} in view; ${sizes}`).toBe(true);
    }
    await closeListPanel(page, p);
  }
});

test("the heading row is opaque in the dark theme too", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await open(page, "all", 640);
  await resize(page, 640, 260);
  for (const p of LIST_PANELS) {
    await openListPanel(page, p);
    await scrollPanel(page, p.panel, "end");
    expect(await heading(page, p), p.panel).toEqual([]);
    await closeListPanel(page, p);
  }
});

test("a short window with more than a page of online-only files: the pager scrolls with the list", async ({ page }) => {
  await open(page, "paged", 640);
  await resize(page, 640, 260);
  const p = LIST_PANELS[1];
  await openListPanel(page, p);
  const sizes = `${p.panel}, paged: ${JSON.stringify(await geometry(page, p))}`;
  console.log(sizes);
  await expect(page.getByTestId("not-local-range")).toHaveText("Showing 1–12 of 1200");
  expect((await geometry(page, p)).listContent, sizes).toBe((await geometry(page, p)).list);
  expect(await endInView(page, p.panel, '[data-testid="not-local-next"]'), `starts out of view; ${sizes}`).toBe(false);
  await page.keyboard.press("End");
  await expect.poll(() => endInView(page, p.panel, '[data-testid="not-local-next"]'), { message: `End; ${sizes}` }).toBe(true);
  expect(await heading(page, p), sizes).toEqual([]);
  await closeListPanel(page, p);
  // Previous is disabled on the first page, so Next is the only stop of the pager.
  await openListPanel(page, p);
  await tabThrough(page, p, "Tab", tabStops(p, p.rowButtons, ["not-local-next"]), sizes);
});

const editorWidth = (page: Page) => page.locator(".editor-column").evaluate((e) => e.getBoundingClientRect().width);
/** The id of the pane holding focus, or what has it instead. */
const focusIn = (page: Page) =>
  page.evaluate(() => {
    const at = document.activeElement as HTMLElement;
    if (at === document.body) return "BODY";
    return at.closest(".pane")?.id ?? (at.closest(".editor-column") ? "editor" : (at.textContent?.trim().slice(0, 20) || at.tagName));
  });

const SMALL = [
  [640, 260],
  [400, 320],
] as const;

// components.md, "Three-pane layout" (#412; NFR-USE-01, FR-NAV-04): below 960px the context pane, and below
// 720px the tree too, are flyovers over the editor.
for (const [width, height] of SMALL) {
  test(`${width}x${height}: the editor has the window, and each side pane is a flyover over it`, async ({ page }) => {
    await open(page, "all", width);
    await resize(page, width, height);
    console.log(`editor at ${width}x${height}: ${await editorWidth(page)}px`);
    expect(await editorWidth(page), "the editor's width").toBe(width);
    await expect(page.locator("#pane-tree")).toBeHidden();
    await expect(page.locator("#pane-context")).toBeHidden();

    for (const [id, name, uncovered] of [
      ["pane-tree", "Files", width - 10],
      ["pane-context", "Context", 10],
    ] as const) {
      const button = page.getByRole("button", { name, exact: true });
      const pane = page.locator(`#${id}`);
      const opened = async () => {
        await button.click();
        await expect(pane).toBeVisible();
        await expect(button).toHaveAttribute("aria-expanded", "true");
        await expect.poll(() => focusIn(page), { message: `${id}: focus moves in` }).toBe(id);
      };
      const closed = async (focus: string) => {
        await expect(pane).toBeHidden();
        await expect(button).toHaveAttribute("aria-expanded", "false");
        await expect.poll(() => focusIn(page), { message: `${id}: focus after closing` }).toBe(focus);
      };

      const look = () =>
        button.evaluate((e) => {
          const r = e.getBoundingClientRect();
          const s = getComputedStyle(e);
          return { small: r.width < 24 || r.height < 24, border: s.borderTopStyle, ground: s.backgroundColor, text: s.color };
        });
      const bar = await page.locator(".titlebar").evaluate((e) => {
        const s = getComputedStyle(e);
        return { ground: s.backgroundColor, text: s.color };
      });
      expect(await look(), `${name} at rest`).toEqual({ small: false, border: "solid", ground: "rgba(0, 0, 0, 0)", text: bar.text });
      await expect(button).not.toHaveAttribute("aria-label");

      await opened();
      // Filled while the pane is up: the bar's text for a ground, the bar's ground for text.
      expect(await look(), `${name} with its pane up`).toEqual({ small: false, border: "solid", ground: bar.text, text: bar.ground });
      await expect(pane).not.toHaveCSS("box-shadow", "none");
      const box = (await pane.boundingBox())!;
      expect(box.x >= 0 && box.x + box.width <= width, `${id} from ${box.x}, ${box.width} wide`).toBe(true);
      expect(await editorWidth(page), `${id} is over the editor, not beside it`).toBe(width);
      await page.keyboard.press("Escape");
      await closed(name);

      await opened();
      await button.click();
      await closed(name);

      await opened();
      const editor = (await page.locator(".editor-column").boundingBox())!;
      await page.mouse.click(uncovered, editor.y + editor.height / 2);
      await closed("editor");
    }

    await expect(page.getByRole("button", { name: "Context", exact: true })).toHaveAttribute("title", "Backlinks and search results");

    // Not modal: focus on the title bar or the strip leaves the flyover up, and an overlay returns to it.
    for (const [id, chord] of [["pane-tree", "Control+1"], ["pane-context", "Control+3"]] as const) {
      await page.keyboard.press(chord);
      await expect.poll(() => focusIn(page)).toBe(id);
      for (const overlay of ["Control+k", "Control+o"]) {
        await page.keyboard.press(overlay);
        await expect.poll(() => focusIn(page), { message: `${overlay} opens over ${id}` }).not.toBe(id);
        await page.keyboard.press("Escape");
        await expect.poll(() => focusIn(page), { message: `Esc in ${overlay} returns to ${id}` }).toBe(id);
        await expect(page.locator(`#${id}`)).toBeVisible();
      }
      await page.getByRole("button", { name: "Context", exact: true }).focus();
      await expect(page.locator(`#${id}`)).toBeVisible();
      await page.getByTestId("theme-switch").focus();
      await expect(page.locator(`#${id}`)).toBeVisible();
      await page.keyboard.press("Control+2");
      await expect(page.locator(`#${id}`)).toBeHidden();
    }

    // The commands that go to a pane bring it up.
    await page.keyboard.press("Control+1");
    await expect.poll(() => focusIn(page)).toBe("pane-tree");
    await page.keyboard.press("Control+2");
    await expect(page.locator("#pane-tree")).toBeHidden();
    await page.keyboard.press("Control+3");
    await expect.poll(() => focusIn(page)).toBe("pane-context");
    await page.keyboard.press("Control+2");
    await expect(page.locator("#pane-context")).toBeHidden();
    // One Esc closes the search and the flyover it was in.
    await page.keyboard.press("Control+Shift+F");
    await expect(page.locator("#pane-context input")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator("#pane-context")).toBeHidden();
    await expect.poll(() => focusIn(page)).toBe("editor");

    // A search that is over leaves nothing behind: in a flyover that was already up, Esc closes the search only.
    await page.keyboard.press("Control+Shift+F");
    await expect(page.locator("#pane-context input")).toBeFocused();
    await page.keyboard.press("Escape");
    await page.keyboard.press("Control+3");
    await expect.poll(() => focusIn(page)).toBe("pane-context");
    await page.keyboard.press("Control+Shift+F");
    await expect(page.locator("#pane-context input")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator("#pane-context")).toBeVisible();
    await expect(page.getByTestId("backlinks")).toBeFocused();
    await page.keyboard.press("Control+2");

    // Focus that cannot go back where it was goes to the editor: the tree, hidden by the search's own flyover,
    // and <body>.
    await page.keyboard.press("Control+1");
    await expect.poll(() => focusIn(page)).toBe("pane-tree");
    await page.keyboard.press("Control+Shift+F");
    await expect(page.locator("#pane-context input")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator("#pane-context")).toBeHidden();
    await expect(page.locator("#pane-tree")).toBeHidden();
    await expect.poll(() => focusIn(page), { message: "Esc, the search opened from the tree" }).toBe("editor");
    await page.evaluate(() => (document.querySelector(".cm-editor-host")!.shadowRoot!.activeElement as HTMLElement).blur());
    expect(await focusIn(page)).toBe("BODY");
    await page.keyboard.press("Control+Shift+F");
    await expect(page.locator("#pane-context input")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect.poll(() => focusIn(page), { message: "Esc, the search opened from <body>" }).toBe("editor");

    // A new note's name prompt, abandoned: back to the editor, and the flyover it was in is gone.
    await page.keyboard.press("Control+n");
    await expect.poll(() => focusIn(page)).toBe("pane-tree");
    await page.keyboard.press("Escape");
    await expect.poll(() => focusIn(page), { message: "Esc in the name prompt" }).toBe("editor");
    await expect(page.locator("#pane-tree")).toBeHidden();

    // The panel stays open inside the pane: the button shows it again.
    await page.keyboard.press("Control+Shift+F");
    await expect(page.locator("#pane-context input")).toBeFocused();
    await page.keyboard.press("Control+2");
    await page.getByRole("button", { name: "Context", exact: true }).click();
    await expect(page.locator("#pane-context input")).toBeFocused();
    // In a flyover that was already up, Esc closes the search only.
    await page.keyboard.press("Escape");
    await expect(page.locator("#pane-context input")).toHaveCount(0);
    await expect(page.locator("#pane-context")).toBeVisible();
    await expect(page.getByTestId("backlinks")).toBeFocused();
    // The same when the search is opened inside it, also after focus went to the title bar.
    await page.getByRole("button", { name: "Context", exact: true }).focus();
    await page.keyboard.press("Control+Shift+F");
    await expect(page.locator("#pane-context input")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator("#pane-context")).toBeVisible();
    await expect(page.getByTestId("backlinks")).toBeFocused();
  });
}

test("docked, a name prompt abandoned returns to the editor", async ({ page }) => {
  await open(page, "all", 1280);
  await page.locator(".cm-content").focus();
  await page.keyboard.press("Control+n");
  await expect.poll(() => focusIn(page)).toBe("pane-tree");
  await page.keyboard.press("Escape");
  await expect.poll(() => focusIn(page)).toBe("editor");
});

test("a title bar button the growing window hides leaves its focus to the editor", async ({ page }) => {
  await open(page, "all", 1280);
  for (const [name, chord] of [["Files", "Control+1"], ["Context", "Control+3"]] as const) {
    await resize(page, 640, 320);
    await page.keyboard.press(chord);
    await page.keyboard.press("Escape");
    await expect(page.getByRole("button", { name, exact: true })).toBeFocused();
    await resize(page, 1280);
    await expect.poll(() => focusIn(page), { message: `${name}, then a wider window` }).toBe("editor");
  }
});

test("search opened beside a docked tree, the window shrunk before Esc: focus is not lost", async ({ page }) => {
  await open(page, "all", 1280);
  // A search run in a small window before, and closed: it has no say in this one.
  await resize(page, 640, 320);
  await page.keyboard.press("Control+Shift+F");
  await expect(page.locator("#pane-context input")).toBeFocused();
  await page.keyboard.press("Escape");
  await resize(page, 1280);
  await page.keyboard.press("Control+1");
  await expect.poll(() => focusIn(page)).toBe("pane-tree");
  await page.keyboard.press("Control+Shift+F");
  await expect(page.locator("#pane-context input")).toBeFocused();
  await resize(page, 640, 320);
  await page.keyboard.press("Escape");
  // The pane stayed up with the focus, so it was already open: the search closes and the backlinks have it.
  await expect.poll(() => focusIn(page)).toBe("pane-context");
});

test("a window that grows back docks the panes, and one that shrinks keeps the pane that has focus", async ({ page }) => {
  await open(page, "all", 1280);
  const tree = page.locator("#pane-tree");
  const context = page.locator("#pane-context");
  await resize(page, 640, 320);
  await page.getByRole("button", { name: "Context", exact: true }).click();
  await expect(context).toBeVisible();
  await resize(page, 1280);
  await expect(tree).toBeVisible();
  await expect(context).toBeVisible();
  expect(await editorWidth(page)).toBe(1280 - 260 - 300);
  await page.keyboard.press("Control+2");
  await resize(page, 400, 320);
  await expect(tree).toBeHidden();
  await expect(context).toBeHidden();

  for (const [id, chord] of [["pane-tree", "Control+1"], ["pane-context", "Control+3"]] as const) {
    await resize(page, 1280);
    await page.keyboard.press(chord);
    await expect.poll(() => focusIn(page)).toBe(id);
    await resize(page, 640, 320);
    await expect(page.locator(`#${id}`)).toBeVisible();
    expect(await focusIn(page)).toBe(id);
  }
});

// #417 (NFR-USE-01): a panel that overflows is reached and scrolled with the keys.
const SCROLLING = [
  { toggle: "settings-problems", panel: "settings-panel", name: /^Settings: 2 values/, tabs: 2 },
  { toggle: "save-failure-toggle", panel: "save-failure-panel", name: /^Not saved$/, tabs: 1 },
] as const;

for (const [width, height] of SMALL) {
  test(`${width}x${height}: the settings and not-saved panels are scrolled with the keys`, async ({ page }) => {
    await open(page, "notsaved", width);
    await resize(page, width, height);
    for (const p of SCROLLING) {
      const panel = page.getByTestId(p.panel);
      await page.getByTestId(p.toggle).focus();
      await page.keyboard.press("Enter");
      await settled(page);
      const over = await panel.evaluate((e) => e.scrollHeight - e.clientHeight);
      expect(over, `${p.panel} overflows`).toBeGreaterThan(0);
      for (let i = 0; i < p.tabs; i++) await page.keyboard.press("Tab");
      await expect(panel, `${p.panel} is a tab stop`).toBeFocused();
      await expect(panel).toHaveRole("group");
      await expect(panel).toHaveAccessibleName(p.name);
      await page.keyboard.press("ArrowDown");
      await expect.poll(() => panel.evaluate((e) => e.scrollTop), { message: `${p.panel}: ArrowDown` }).toBeGreaterThan(0);
      // Still first: a key pressed while the arrow's smooth scroll runs is dropped.
      await expect
        .poll(
          async () => {
            const at = await panel.evaluate((e) => e.scrollTop);
            await page.waitForTimeout(100);
            return (await panel.evaluate((e) => e.scrollTop)) - at;
          },
          { message: `${p.panel}: stands still` },
        )
        .toBe(0);
      await page.keyboard.press("End");
      await expect
        .poll(() => panel.evaluate((e) => e.scrollHeight - e.clientHeight - e.scrollTop), { message: `${p.panel}: End` })
        .toBeLessThan(1);
      await page.keyboard.press("Escape");
      await expect(panel).toBeHidden();
      await expect(page.getByTestId(p.toggle)).toBeFocused();
    }
  });
}

test("a panel that does not overflow is not a tab stop", async ({ page }) => {
  await open(page, "all", 1280);
  await page.getByTestId("settings-problems").click();
  await settled(page);
  await expect(page.getByTestId("settings-panel")).toHaveAttribute("tabindex", "-1");
  await expect(page.getByTestId("blocked-compare")).toHaveCSS("border-top-style", "solid");
  // The same panel, open, as the window shortens and lengthens (its cap is half the window).
  await resize(page, 1280, 100);
  await expect(page.getByTestId("settings-panel")).toHaveAttribute("tabindex", "0");
  await page.getByTestId("settings-panel").focus();
  await resize(page, 1280, 720);
  // It stops being a tab stop and keeps the focus it has.
  await expect(page.getByTestId("settings-panel")).toHaveAttribute("tabindex", "-1");
  await expect(page.getByTestId("settings-panel")).toBeFocused();
});

// index-state-copy.md, "Index unavailable" (#394; NFR-REL-01, NFR-USE-01): the item in the crowded strip, its
// words and `Try again` never cut, and its panel among the others.
const OFF_BUTTONS = ["index-off-toggle", "index-strip-retry", ...BUTTONS];

test("search off: the item and its buttons are usable at each width", async ({ page }) => {
  await open(page, "off", 1280);
  for (const width of [1280, 960, 720, 640, 400]) {
    await resize(page, width);
    const now = await strip(page);
    const compact = width < 720;
    if (compact) await expect(page.getByTestId("index-strip-retry")).toBeHidden();
    expect(now.buttons, `buttons at ${width}`).toEqual(compact ? OFF_BUTTONS.filter((b) => b !== "index-strip-retry") : OFF_BUTTONS);
    expect(now.wrong, `at ${width}`).toEqual([]);
    const words = await page.getByTestId("index-off-toggle").evaluate((button) => {
      const shown = Array.from(button.querySelectorAll("span")).filter((e) => e.checkVisibility());
      return shown.map((e) => ({ text: e.textContent!.trim(), cut: e.scrollWidth > e.clientWidth + 1, width: e.getBoundingClientRect().width }));
    });
    // Described by the strip's words, not by the title, which also holds the developer timings.
    await expect(page.getByTestId("index-off-toggle")).toHaveAccessibleDescription("Search is off; your notes are not affected");
    if (compact) {
      await expect(page.getByTestId("index-off-toggle").locator(".index-off-short")).toHaveCSS("text-decoration-line", "underline");
      expect(words.map((w) => [w.text, w.cut])).toEqual([["Search off", false]]);
    } else {
      expect(words.map((w) => w.text)).toEqual(["Search is off; your notes are not affected", "What to do"]);
      expect(words[1].cut, `What to do at ${width}`).toBe(false);
      expect(now.indexWidth, `the item at ${width}`).toBeGreaterThanOrEqual(167.5);
      await expect(page.getByTestId("index-strip-retry")).toHaveCSS("border-top-style", "solid");
    }
  }
});

for (const [width, height] of SMALL) {
  for (const scheme of ["light", "dark"] as const) {
    test(`search off, ${width}x${height}, ${scheme}: the panel is inside the window and worked with the keys`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme });
      await open(page, "off", width);
      await resize(page, width, height);
      const toggle = page.getByTestId("index-off-toggle");
      const panel = page.getByTestId("index-panel");
      await toggle.focus();
      await page.keyboard.press("Enter");
      await expect.poll(() => inside(page, "index-panel", "index-off-toggle")).toEqual([]);
      await expect(panel).toHaveCSS("background-color", /^rgb\(/);
      await expect(panel).toHaveRole("dialog");
      await expect(panel).toHaveAccessibleName("Search is off; your notes are not affected");
      if (height < 300) await scrollsTo(page, "index-panel", '[data-testid="index-panel-retry"]');
      await toggle.focus();
      // Tab goes into the panel: the panel itself first when it has to be scrolled, then its button.
      await panel.evaluate((e) => (e.scrollTop = 0));
      const scrolls = await panel.evaluate((e) => e.scrollHeight > e.clientHeight);
      await page.keyboard.press("Tab");
      if (scrolls) {
        await expect(panel).toBeFocused();
        await page.keyboard.press("Tab");
      }
      await expect(page.getByTestId("index-panel-retry")).toBeFocused();
      expect(await endInView(page, "index-panel", '[data-testid="index-panel-retry"]')).toBe(true);
      await page.keyboard.press("Escape");
      await expect(panel).toBeHidden();
      await expect(toggle).toBeFocused();
      // The other panels of the strip, with this item in it.
      for (const [button, other] of PANELS) {
        await page.getByTestId(button).click();
        await expect.poll(() => inside(page, other, button), { message: other }).toEqual([]);
        await page.keyboard.press("Escape");
        await expect(page.getByTestId(other)).toBeHidden();
      }
    });
  }
}

test("search off: the open panel stays inside the window as it narrows and widens", async ({ page }) => {
  await open(page, "off", 1280);
  await page.getByTestId("index-off-toggle").click();
  for (const width of [1280, 960, 720, 719, 640, 400, 900, 1280]) {
    await resize(page, width);
    await expect.poll(() => inside(page, "index-panel", "index-off-toggle"), { message: `at ${width}` }).toEqual([]);
  }
});

// screens/unread-notes.md (#402; NFR-USE-01): the item shared by names and notes, and its panel with both.
test("unread notes beside refused names: the strip stays usable, and reads Left out below the compact width", async ({ page }) => {
  await open(page, "unread", 1280);
  const button = page.getByTestId("refused-names");
  for (const width of [1280, 960, 720, 719, 640, 400]) {
    await resize(page, width);
    const now = await strip(page);
    expect(now.buttons, `the buttons at ${width}`).toEqual(BUTTONS);
    expect(now.wrong, `at ${width}`).toEqual([]);
    expect(await button.innerText(), `the item at ${width}`).toBe(width < 720 ? "Left out" : "3 names, 3 notes left out");
    await expect(button).toHaveAttribute("title", "3 names, 3 notes left out");
  }
});

for (const [width, height] of [
  [1280, 720],
  [640, 260],
  [400, 320],
] as const) {
  test(`unread notes, ${width}x${height}: one scroller under a heading that stays, worked with the keys`, async ({ page }) => {
    await open(page, "unread", width);
    await resize(page, width, height);
    const p = LIST_PANELS[0];
    await page.getByTestId(p.button).click();
    await expect.poll(() => inside(page, p.panel, p.button), { message: p.panel }).toEqual([]);
    await expect(page.getByTestId("unread-row")).toHaveCount(3);
    await expect(page.locator(p.list)).toBeVisible();
    const g = await geometry(page, p);
    const sizes = `${width}x${height}: ${JSON.stringify(g)}`;
    expect(g.listContent, `the names list does not scroll by itself; ${sizes}`).toBe(g.list);
    for (const to of ["top", "end"] as const) {
      await scrollPanel(page, p.panel, to);
      expect(await heading(page, p), `scrolled to the ${to}; ${sizes}`).toEqual([]);
    }
    expect(await endInView(page, p.panel, p.end), `the names' footer can be reached; ${sizes}`).toBe(true);
    await scrollPanel(page, p.panel, "top");
    await page.getByTestId(p.panel).focus();
    // Two Opens (none for bytes that are not UTF-8), then the names list; and back, under the heading row.
    const stops = ["close", "row 0", "row 1", "list"];
    const rows = { ...p, list: ".refused-list" };
    for (const [key, order] of [["Tab", stops], ["Shift+Tab", stops.slice(0, -1).reverse()]] as const) {
      for (const stop of order) {
        await page.keyboard.press(key);
        await settled(page);
        const at = await page.evaluate(
          ({ head, list }) => {
            const element = document.activeElement as HTMLElement;
            const around = element.closest('[data-testid="refused-panel"]');
            if (!around) return "outside the panel";
            if (element.dataset.testid === "refused-close") return "close";
            if (element.matches(list)) return "list";
            const r = element.getBoundingClientRect();
            const top = around.querySelector(head)!.getBoundingClientRect().bottom;
            if (r.top < top - 0.5 || r.bottom > around.getBoundingClientRect().bottom + 0.5) return "out of view";
            return `row ${Array.from(around.querySelectorAll('[data-testid="unread-open"]')).indexOf(element)}`;
          },
          { head: rows.head, list: rows.list },
        );
        expect(at, `${key} to ${stop}; ${sizes}`).toBe(stop);
      }
    }
    await closeListPanel(page, p);
    await expect(page.getByTestId(p.button)).toBeFocused();
  });
}

// #419 (NFR-USE-01, FR-NAV-01, US-05; ADR-0006): Esc in an overlay gives the focus back to where it came from.
for (const [overlay, chord] of [["the command palette", "Control+k"], ["the quick switcher", "Control+o"]] as const) {
  test(`Esc in ${overlay} returns the focus: the editor, the tree, the backlinks`, async ({ page }) => {
    await open(page, "all", 1280);
    const roundTrip = async (from: string) => {
      await page.keyboard.press(chord);
      await expect.poll(() => focusIn(page), { message: `${overlay} opened from ${from}` }).not.toBe(from);
      await page.keyboard.press("Escape");
      await expect.poll(() => focusIn(page), { message: `Esc, back to ${from}` }).toBe(from);
    };
    await page.locator(".cm-content").focus();
    await roundTrip("editor");
    await page.keyboard.type("typed after");
    await expect(page.locator(".cm-content")).toContainText("typed after");
    await page.keyboard.press("Control+1");
    await expect.poll(() => focusIn(page)).toBe("pane-tree");
    await roundTrip("pane-tree");
    await page.keyboard.press("Control+3");
    await expect.poll(() => focusIn(page)).toBe("pane-context");
    await roundTrip("pane-context");
    await expect(page.getByTestId("backlinks")).toBeFocused();
  });
}

// #418 (NFR-USE-01, FR-NAV-01): Ctrl+B and Ctrl+. close and show the side panes.
const PANE_KEYS = [
  ["pane-tree", "Control+b", "Control+1", 260, "Toggle file tree"],
  ["pane-context", "Control+Period", "Control+3", 300, "Toggle context pane"],
] as const;

test("docked: each side pane closes and shows by its key, and focus inside goes to the editor", async ({ page }) => {
  await open(page, "all", 1280);
  const text = () => page.locator(".cm-content").innerText();
  const docked = await editorWidth(page);
  for (const [id, key, goTo, width, name] of PANE_KEYS) {
    const pane = page.locator(`#${id}`);
    await page.locator(".cm-content").focus();
    const before = await text();
    await page.keyboard.press(key);
    await expect(pane).toBeHidden();
    expect(await editorWidth(page), `the editor without ${id}`).toBe(docked + width);
    expect(await focusIn(page), "focus in the editor is left there").toBe("editor");
    expect(await text(), `${key} writes nothing`).toBe(before);
    await page.keyboard.press(key);
    await expect(pane).toBeVisible();
    expect(await editorWidth(page)).toBe(docked);
    expect(await focusIn(page), "showing a pane takes no focus").toBe("editor");

    await page.keyboard.press(goTo);
    await expect.poll(() => focusIn(page)).toBe(id);
    await page.keyboard.press(key);
    await expect(pane).toBeHidden();
    await expect.poll(() => focusIn(page), { message: `focus was in ${id}` }).toBe("editor");
    await page.keyboard.type("z");
    await expect(page.locator(".cm-content")).toContainText("z");

    // What goes to the pane brings it back; and it stays closed through a small window and out again.
    await page.keyboard.press(goTo);
    await expect(pane).toBeVisible();
    await expect.poll(() => focusIn(page)).toBe(id);
    await page.keyboard.press("Control+2");
    await page.keyboard.press(key);
    await resize(page, 640, 320);
    await expect(pane).toBeHidden();
    await resize(page, 1280);
    await expect(pane).toBeHidden();

    // The palette command does the same.
    await page.keyboard.press("Control+k");
    await page.getByRole("option", { name: new RegExp(`^${name}`) }).click();
    await expect(pane).toBeVisible();
    await expect.poll(() => focusIn(page)).toBe("editor");
  }
  // Search shows a closed context pane.
  await page.keyboard.press("Control+Period");
  await page.keyboard.press("Control+Shift+F");
  await expect(page.locator("#pane-context input")).toBeFocused();
});

for (const [width, height] of SMALL) {
  test(`${width}x${height}: the pane keys open and close the flyovers`, async ({ page }) => {
    await open(page, "all", width);
    await resize(page, width, height);
    await page.locator(".cm-content").focus();
    for (const [id, key] of PANE_KEYS) {
      const pane = page.locator(`#${id}`);
      await page.keyboard.press(key);
      await expect(pane).toBeVisible();
      await expect.poll(() => focusIn(page)).toBe(id);
      expect(await editorWidth(page), "over the editor").toBe(width);
      await page.keyboard.press(key);
      await expect(pane).toBeHidden();
      await expect.poll(() => focusIn(page)).toBe("editor");
    }
    // A flyover that is up when the window grows docks, even if the pane had been closed there.
    await resize(page, 1280);
    await page.keyboard.press("Control+b");
    await expect(page.locator("#pane-tree")).toBeHidden();
    await resize(page, width, height);
    await page.keyboard.press("Control+b");
    await resize(page, 1280);
    await expect(page.locator("#pane-tree")).toBeVisible();
    await expect.poll(() => focusIn(page)).toBe("pane-tree");
  });
}

test("with no note open, focus in a closing pane does not fall to <body>", async ({ page }) => {
  await open(page, "clean", 1280);
  for (const width of [1280, 640]) {
    await resize(page, width);
    for (const [id, key, goTo] of PANE_KEYS) {
      await page.keyboard.press(goTo);
      await expect.poll(() => focusIn(page)).toBe(id);
      await page.keyboard.press(key);
      await expect(page.locator(`#${id}`)).toBeHidden();
      await page.waitForTimeout(100); // the engine's own focus fix-up has run
      expect(await page.evaluate(() => document.activeElement?.tagName), `${id} at ${width}`).not.toBe("BODY");
    }
  }
});

// #418: with both panes closed the title bar says so and brings each back.
const PANE_BUTTONS = [
  ["Files", "pane-tree", "Control+b", "Control+1"],
  ["Context", "pane-context", "Control+Period", "Control+3"],
] as const;
const onBody = (page: Page) => page.evaluate(() => document.activeElement === document.body);

test("a closed docked pane shows its title bar button, which docks it and takes focus there", async ({ page }) => {
  await open(page, "all", 1280);
  for (const [name, id, key] of PANE_BUTTONS) {
    const button = page.locator(".pane-toggles").getByRole("button", { name });
    await expect(button).toBeHidden();
    for (const by of ["mouse", "Enter", "Space"]) {
      await page.locator(".cm-content").focus();
      await page.keyboard.press(key);
      await expect(button).toBeVisible();
      await expect(button).toHaveAttribute("aria-expanded", "false");
      await expect(page.locator(`#${id}`)).toBeHidden();
      if (by === "mouse") await button.click();
      else {
        await button.focus();
        await page.keyboard.press(by);
      }
      await expect(page.locator(`#${id}`)).toBeVisible();
      await expect(button).toBeHidden();
      await page.waitForTimeout(100); // the engine's own focus fix-up has run
      expect(await focusIn(page), `${name} by ${by}`).toBe(id);
    }
    // The button also goes by the key, with the focus on it.
    await page.keyboard.press(key);
    await button.focus();
    await page.keyboard.press(key);
    await expect(button).toBeHidden();
    await page.waitForTimeout(100);
    expect(await onBody(page), `${name}, gone by its key`).toBe(false);
  }
});

test("a press beside a closed pane's button moves focus nowhere else", async ({ page }) => {
  await open(page, "all", 1280);
  await page.keyboard.press("Control+b");
  const button = page.locator(".pane-toggles").getByRole("button", { name: "Files" });
  await button.focus();
  await page.locator(".titlebar .vault").click();
  await page.waitForTimeout(100);
  expect(await focusIn(page)).not.toBe("editor");
});

test("720 to 1000 px: both buttons stay whole in the title bar beside a long vault path", async ({ page }) => {
  await open(page, "all", 1280);
  await page.keyboard.press("Control+b");
  await page.keyboard.press("Control+Period");
  await page.evaluate(() => (document.querySelector(".titlebar .vault")!.textContent = "/home/a/" + "quarterly-planning-notes-".repeat(12)));
  for (const width of [720, 800, 959, 960, 1000]) {
    await resize(page, width);
    for (const [name] of PANE_BUTTONS) {
      const box = (await page.locator(".pane-toggles").getByRole("button", { name }).boundingBox())!;
      expect(box.width >= 24 && box.height >= 24, `${name} at ${width}: ${box.width}x${box.height}`).toBe(true);
      expect(box.x >= 0 && box.x + box.width <= width, `${name} inside ${width}`).toBe(true);
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
  }
});

test("a half-typed name is still there after the tree is closed and shown", async ({ page }) => {
  await open(page, "all", 1280);
  for (const [width, back] of [[1280, "Control+b"], [1280, "button"], [640, "Control+b"]] as const) {
    await resize(page, width);
    await page.keyboard.press("Control+n");
    const input = page.getByTestId("tree-prompt").locator("input");
    await expect(input).toBeFocused();
    await input.fill("Half a na");
    await page.keyboard.press("Control+b");
    await expect(input).toBeHidden();
    await page.waitForTimeout(100);
    expect(await onBody(page)).toBe(false);
    await page.keyboard.press("Enter"); // does not reach a hidden prompt
    if (back === "button") await page.locator(".pane-toggles").getByRole("button", { name: "Files" }).click();
    else await page.keyboard.press(back);
    await expect(input).toBeVisible();
    await expect(input).toHaveValue("Half a na");
    await page.keyboard.press("Control+n");
    await expect(input).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(input).toHaveCount(0);
  }
});
test("search off: narrowing under a focused Try again does not leave focus on <body>", async ({ page }) => {
  await open(page, "off", 1280);
  await page.getByTestId("index-strip-retry").focus();
  await resize(page, 640);
  await expect(page.getByTestId("index-strip-retry")).toBeHidden();
  await expect.poll(() => focusIn(page)).toBe("editor");
});

// #421 (NFR-USE-01, FR-NAV-01, FR-EDT-01, US-05; components.md, "Where focus returns from a strip panel").
const RETURNING = [
  { name: "names not shown", button: "refused-names", panel: "refused-panel", close: "refused-close", command: "Show names not shown" },
  { name: "files online only", button: "not-local-count", panel: "not-local-panel", close: "not-local-close", command: "Show files online only" },
] as const;

for (const p of RETURNING) {
  const fromPalette = async (page: Page) => {
    await page.keyboard.press("Control+k");
    await page.keyboard.type(p.command);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId(p.panel)).toBeFocused();
  };
  const closeBy = async (page: Page, way: "Escape" | "Close") => {
    if (way === "Escape") await page.keyboard.press("Escape");
    else await page.getByTestId(p.close).click();
    await expect(page.getByTestId(p.panel)).toHaveCount(0);
  };

  for (const way of ["Escape", "Close"] as const) {
    test(`${p.name}, opened from the editor's palette and closed by ${way}: typing goes on`, async ({ page }) => {
      await open(page, "all", 1280);
      await page.locator(".cm-content").focus();
      await fromPalette(page);
      await closeBy(page, way);
      await expect.poll(() => focusIn(page)).toBe("editor");
      await page.keyboard.type("typed after");
      await expect(page.locator(".cm-content")).toContainText("typed after");
    });

    // `unfocused`: a press that does not focus the button, as in WebKit.
    test(`${p.name}, opened from its button (unfocused press) and closed by ${way}: the button`, async ({ page }) => {
      await open(page, "all", 1280);
      await page.locator(".cm-content").focus();
      await page.getByTestId(p.button).evaluate((button) => (button as HTMLElement).click());
      await expect(page.getByTestId(p.panel)).toBeFocused();
      await closeBy(page, way);
      await expect(page.getByTestId(p.button)).toBeFocused();
    });
  }

  test(`${p.name}: the tree from its palette, and the button when the button closes it`, async ({ page }) => {
    await open(page, "all", 1280);
    await page.keyboard.press("Control+1");
    await expect.poll(() => focusIn(page)).toBe("pane-tree");
    await fromPalette(page);
    await closeBy(page, "Escape");
    await expect.poll(() => focusIn(page)).toBe("pane-tree");

    await page.locator(".cm-content").focus();
    await fromPalette(page);
    await page.getByTestId(p.button).evaluate((button) => (button as HTMLElement).click());
    await expect(page.getByTestId(p.button)).toBeFocused();
  });

  test(`${p.name}: the strip button when what it was opened from has gone`, async ({ page }) => {
    await open(page, "all", 1280);
    await page.keyboard.press("Control+1");
    await expect.poll(() => focusIn(page)).toBe("pane-tree");
    await fromPalette(page);
    await page.evaluate(() => document.querySelector("#pane-tree")!.setAttribute("style", "display: none"));
    await closeBy(page, "Escape");
    await expect(page.getByTestId(p.button)).toBeFocused();
  });
}

// A press that lands on nothing focusable must not leave typing nowhere (#421, NFR-USE-01).
for (const [overlay, chord, id] of [["the command palette", "Control+k", "command-palette"], ["the quick switcher", "Control+o", "quick-switcher"]] as const) {
  test(`a press beside ${overlay}: typing goes on`, async ({ page }) => {
    await open(page, "all", 1280);
    await page.locator(".cm-content").focus();
    await page.keyboard.press(chord);
    await expect(page.getByTestId(id).locator("input")).toBeFocused();
    await page.mouse.click(10, 600);
    await expect(page.getByTestId(id)).toHaveCount(0);
    await expect.poll(() => focusIn(page)).toBe("editor");
    await page.keyboard.type("typed after");
    await expect(page.locator(".cm-content")).toContainText("typed after");
  });
}

for (const p of RETURNING) {
  const openFromEditor = async (page: Page) => {
    await open(page, "all", 1280);
    await page.locator(".cm-content").focus();
    await page.keyboard.press("Control+k");
    await page.keyboard.type(p.command);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId(p.panel)).toBeFocused();
  };

  test(`${p.name}, a press on nothing focusable: typing goes on`, async ({ page }) => {
    await openFromEditor(page);
    await page.getByTestId("index-state").click();
    await expect(page.getByTestId(p.panel)).toHaveCount(0);
    await expect.poll(() => focusIn(page)).toBe("editor");
    await page.keyboard.type("typed after");
    await expect(page.locator(".cm-content")).toContainText("typed after");
  });

  test(`${p.name}, a press on something focusable focuses it`, async ({ page }) => {
    await openFromEditor(page);
    await page.getByTestId("backlinks").click();
    await expect(page.getByTestId(p.panel)).toHaveCount(0);
    await page.waitForTimeout(100); // nothing takes it back afterwards
    expect(await focusIn(page)).toBe("pane-context");
  });
}

for (const way of ["Escape", "a press on nothing focusable"] as const) {
  test(`unread notes from the editor's palette, closed by ${way}: typing goes on`, async ({ page }) => {
    await open(page, "unread", 1280);
    await page.locator(".cm-content").focus();
    await page.keyboard.press("Control+k");
    await page.keyboard.type("Show notes Serat could not read");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("refused-panel")).toBeFocused();
    if (way === "Escape") await page.keyboard.press("Escape");
    else await page.getByTestId("index-state").click();
    await expect(page.getByTestId("refused-panel")).toHaveCount(0);
    await expect.poll(() => focusIn(page)).toBe("editor");
    await page.keyboard.type("typed after");
    await expect(page.locator(".cm-content")).toContainText("typed after");
  });
}

// A link of a query result cancels the press; the cell is a guard.
// The reviewer's case: a query result keeps the editor's focus on a press (preventDefault), and the panel of
// names, which fades out, still holds it then.
for (const [what, target] of [["a cell", ".serat-query tbody td:nth-child(2)"], ["a link", ".serat-query a.serat-query-link"]] as const) {
  test(`names not shown, a press on ${what} of a query result: focus is not left on the body`, async ({ page }) => {
    await open(page, "query", 1280);
    await expect(page.locator(".serat-query tbody tr")).toHaveCount(3);
    await page.locator(".cm-content").focus();
    await page.keyboard.press("Control+k");
    await page.keyboard.type("Show names not shown");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("refused-panel")).toBeFocused();
    await page.locator(target).first().click();
    await expect(page.getByTestId("refused-panel")).toHaveCount(0);
    await page.waitForTimeout(100);
    expect(await focusIn(page)).toBe("editor");
  });
}

// #418, review: what was opened from a pane that has closed since.
test("the online-only list opened from search, the pane then closed: Esc gives focus to the document", async ({ page }) => {
  await open(page, "all", 1280);
  await page.keyboard.press("Control+Shift+F");
  await page.locator("#pane-context input").fill("budget");
  await page.keyboard.press("Enter");
  await page.getByTestId("search-online-only-show").click();
  await expect(page.getByTestId("not-local-panel")).toBeFocused();
  await page.keyboard.press("Control+Period");
  await expect(page.locator("#pane-context")).toBeHidden();
  await page.keyboard.press("Escape");
  await page.waitForTimeout(100);
  expect(await focusIn(page)).toBe("editor");
});

test("search asked again for a closed pane: Esc goes back to where this press came from", async ({ page }) => {
  await open(page, "all", 1280);
  await page.keyboard.press("Control+1");
  await expect.poll(() => focusIn(page)).toBe("pane-tree");
  await page.keyboard.press("Control+Shift+F");
  await expect(page.locator("#pane-context input")).toBeFocused();
  await page.keyboard.press("Control+Period");
  await expect.poll(() => focusIn(page)).toBe("editor");
  await page.keyboard.press("Control+Shift+F");
  await expect(page.locator("#pane-context input")).toBeFocused();
  await page.keyboard.press("Escape");
  await page.waitForTimeout(100);
  expect(await focusIn(page)).toBe("editor");
});

// A press that only moves focus to a box around where it came from is a press on nothing (#421). WebKit does
// this on the editor's scrollbar; here the scroller is made focusable to stand for it.
for (const p of RETURNING) {
  test(`${p.name}, a press that focuses only the editor's scroller: typing goes on`, async ({ page }) => {
    await open(page, "all", 1280);
    await page.locator(".cm-scroller").evaluate((scroller) => scroller.setAttribute("tabindex", "-1"));
    await page.locator(".cm-content").focus();
    await page.keyboard.press("Control+k");
    await page.keyboard.type(p.command);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId(p.panel)).toBeFocused();
    const box = (await page.locator(".cm-scroller").boundingBox())!;
    await page.mouse.click(box.x + 4, box.y + box.height / 2); // the scroller's own padding, beside the text
    await expect(page.getByTestId(p.panel)).toHaveCount(0);
    await expect
      .poll(() => page.evaluate(() => document.querySelector(".cm-editor-host")!.shadowRoot!.activeElement?.classList.contains("cm-content")))
      .toBe(true);
    await page.keyboard.type("typed after");
    await expect(page.locator(".cm-content")).toContainText("typed after");
  });
}

// The editor's scroller is a box around the document: the document takes the focus however the panel was opened.
const OPENED_ELSEWHERE = [
  { from: "its strip button", panel: "refused-panel", open: (page: Page) => page.getByTestId("refused-names").click() },
  { from: "its strip button", panel: "not-local-panel", open: (page: Page) => page.getByTestId("not-local-count").click() },
  {
    from: "a line of the search panel",
    panel: "not-local-panel",
    open: async (page: Page) => {
      await page.keyboard.press("Control+Shift+F");
      await page.locator("#pane-context input").fill("budget");
      await page.keyboard.press("Enter");
      await page.getByTestId("search-online-only-show").click();
    },
  },
];
for (const c of OPENED_ELSEWHERE) {
  test(`${c.panel} opened from ${c.from}, a press that focuses the editor's scroller: typing goes on`, async ({ page }) => {
    await open(page, "all", 1280);
    await page.locator(".cm-scroller").evaluate((scroller) => scroller.setAttribute("tabindex", "-1"));
    await page.locator(".cm-content").focus();
    await c.open(page);
    await expect(page.getByTestId(c.panel)).toBeFocused();
    const box = (await page.locator(".cm-scroller").boundingBox())!;
    await page.mouse.click(box.x + 4, box.y + box.height / 2);
    await expect(page.getByTestId(c.panel)).toHaveCount(0);
    await expect
      .poll(() => page.evaluate(() => document.querySelector(".cm-editor-host")!.shadowRoot!.activeElement?.classList.contains("cm-content")))
      .toBe(true);
  });
}

// #427: what is greyed looks greyed, and says why on screen.
test("matched letters in a greyed palette row take the row's grey, selected or not", async ({ page }) => {
  await open(page, "all", 1280);
  await page.keyboard.press("Control+k");
  await page.keyboard.type("Download");
  const rows = page.locator(".overlay-row.unavailable");
  await expect(rows).toHaveCount(2);
  for (const row of [rows.nth(0), rows.nth(1)]) {
    const colour = (selector: string) => row.locator(selector).first().evaluate((e) => getComputedStyle(e).color);
    expect(await colour(".hit")).toBe(await colour(".main"));
    await expect(row.locator(".hit").first()).toHaveCSS("font-weight", "600");
  }
});

for (const [width, height] of [[1280, 720], ...SMALL] as const) {
  test(`${width}x${height}: a greyed menu item says why, inside the menu and the window`, async ({ page }) => {
    await open(page, "rows", width);
    await resize(page, width, height);
    await page.keyboard.press("Control+1");
    const row = page.locator('[data-path="Other.md"]');
    await expect(row).toBeVisible();
    // At the window's lower edge, where the line would otherwise run out of it.
    await row.evaluate((e, y) => e.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 200, clientY: y })), height - 8);
    const menu = page.getByTestId("tree-context-menu");
    await expect(menu).toBeFocused();
    const strips = page.locator(".serat-tree-menu-edge");
    await expect(strips, "all of it fits").toHaveCount(0);
    const wide = (await menu.boundingBox())!.width;
    // Beside the right edge it is as wide, and no label wraps.
    for (const item of await menu.getByRole("menuitem").all()) expect((await item.boundingBox())!.height).toBeLessThan(32);
    const line = page.getByTestId("tree-menu-reason");
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    await expect(line).toHaveText(/^Not available yet\./);
    const box = (await menu.boundingBox())!;
    expect(box.width, "the line does not widen the menu").toBe(wide);
    expect(box.x >= 0 && box.y >= 0 && box.x + box.width <= width, JSON.stringify(box)).toBe(true);
    expect(box.y + box.height, "inside the window").toBeLessThanOrEqual(height);
    // In a window too short for all of it the menu scrolls: the line, and the item tried, are what is seen.
    await expect(line).toBeInViewport({ ratio: 1 });
    await expect(menu.locator('[data-item="trash"]')).toBeInViewport({ ratio: 1 });
    // With the line it is taller than 260 and nothing else here: scrolled to its end, more is above.
    await expect(page.getByTestId("tree-menu-more-up")).toHaveCount(height === 260 ? 1 : 0);
    await expect(page.getByTestId("tree-menu-more-down")).toHaveCount(0);
    if (height === 260) {
      // Over the items, the menu's width, and a click on it does nothing to what it covers.
      const strip = (await page.getByTestId("tree-menu-more-up").locator("span").boundingBox())!;
      const now = (await menu.boundingBox())!;
      expect([strip.y - now.y, strip.height, strip.width]).toEqual([1, 16, now.width - 2]);
      await page.mouse.click(strip.x + strip.width / 2, strip.y + strip.height / 2);
      await expect(menu).toBeVisible();
      await expect(line).toHaveText(/^Not available yet\./);
    }
    await page.keyboard.press("Home");
    await expect(strips).toHaveCount(0);
    await expect(menu.locator('[data-item="insert-link"]')).toBeInViewport({ ratio: 1 });
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    await page.keyboard.press("ArrowUp");
    await expect(line).toHaveText("");
    await page.keyboard.press("Space");
    await expect(line).toHaveText(/^Not available yet\./);
    await page.keyboard.press("Escape");
    await expect(menu).toHaveCount(0);
  });
}

test("a menu taller than the window: a strip at each edge with more beyond, and the active item clear of both", async ({ page }) => {
  await open(page, "rows", 640);
  await resize(page, 640, 120);
  await page.keyboard.press("Control+1");
  const row = page.locator('[data-path="Other.md"]');
  await row.evaluate((e) => e.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 200, clientY: 60 })));
  const menu = page.getByTestId("tree-context-menu");
  await expect(menu).toBeFocused();
  const up = page.getByTestId("tree-menu-more-up");
  const down = page.getByTestId("tree-menu-more-down");
  await expect(up).toHaveCount(0);
  await expect(down).toHaveCount(1);
  await expect(down).toHaveAttribute("aria-hidden", "true");
  await expect(menu.getByRole("button")).toHaveCount(0);

  // Under the lower strip is an enabled item or a greyed one: neither is reached.
  const strip = (await down.locator("span").boundingBox())!;
  await page.mouse.click(strip.x + strip.width / 2, strip.y + strip.height / 2);
  await expect(menu).toBeVisible();
  await expect(page.getByTestId("tree-menu-reason")).toHaveText("");

  const clear = async (key: string) => {
    await page.keyboard.press(key);
    await expect
      .poll(
        () =>
          menu.evaluate((m) => {
            const item = m.querySelector(".serat-tree-menu-item.active")!.getBoundingClientRect();
            const over = [...m.querySelectorAll(".serat-tree-menu-edge span")].map((s) => s.getBoundingClientRect());
            return over.filter((s) => item.top < s.bottom - 0.5 && item.bottom > s.top + 0.5).length;
          }),
        { message: key },
      )
      .toBe(0);
  };
  for (const key of ["ArrowDown", "ArrowDown", "ArrowDown", "ArrowDown"]) await clear(key);
  await expect(up).toHaveCount(1);
  await expect(down).toHaveCount(1);
  for (const key of ["ArrowDown", "ArrowUp", "ArrowUp", "ArrowUp", "ArrowUp", "ArrowUp", "End"]) await clear(key);
  await expect(down).toHaveCount(0);
  // By the wheel too.
  await menu.evaluate((m) => (m.scrollTop = 0));
  await expect(up).toHaveCount(0);
  await expect(down).toHaveCount(1);
  // The window grows with the menu open: it all fits, and the strips go.
  await resize(page, 640, 720);
  await expect(page.locator(".serat-tree-menu-edge")).toHaveCount(0);
});

// #429: the menu leaves room for its reason when it opens, so nothing moves under a pointer at rest.
async function menuAt(page: Page, y: number) {
  await page.locator('[data-path="Other.md"]').evaluate((e, at) => e.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 200, clientY: at })), y);
  const menu = page.getByTestId("tree-context-menu");
  await expect(menu).toBeFocused();
  return menu;
}

test("near the foot of the window the menu does not move when the reason appears", async ({ page }) => {
  await open(page, "rows", 1280);
  const menu = await menuAt(page, 720 - 250);
  const before = (await menu.boundingBox())!;
  const item = (await menu.locator('[data-item="rename"]').boundingBox())!;
  await page.mouse.click(item.x + 20, item.y + item.height / 2);
  const line = page.getByTestId("tree-menu-reason");
  await expect(line).toHaveText(/^Not available yet\./);
  await page.mouse.move(item.x + 21, item.y + item.height / 2);
  await page.waitForTimeout(100);
  await expect(line).toHaveText(/^Not available yet\./);
  const after = (await menu.boundingBox())!;
  expect([after.x, after.y]).toEqual([before.x, before.y]);
  expect(after.y + after.height).toBeLessThanOrEqual(720);
});

for (const [width, height, y] of [[1280, 720, 720 - 200], [640, 260, 200], [640, 200, 150]] as const) {
  test(`${width}x${height}: a double click on a greyed Insert link runs nothing else`, async ({ page }) => {
    await open(page, "rows", width);
    await page.locator('[data-path="pic.png"]').evaluate((e) => (e as HTMLElement).click());
    await expect(page.locator(".editor-column .cm-editor-host")).toBeHidden();
    await resize(page, width, height);
    if (width < 1280) await page.keyboard.press("Control+1");
    const menu = await menuAt(page, y);
    const item = menu.locator('[data-item="insert-link"]');
    await expect(item).toHaveAttribute("aria-disabled", "true");
    const box = (await item.boundingBox())!;
    await page.mouse.dblclick(box.x + 20, box.y + box.height / 2);
    await page.waitForTimeout(100);
    await expect(menu).toBeVisible();
    await expect(page.locator("form input")).toHaveCount(0);
  });
}

test("a window narrower than the menu keeps it inside", async ({ page }) => {
  await open(page, "rows", 640);
  await resize(page, 200, 160);
  await page.keyboard.press("Control+1");
  const menu = await menuAt(page, 100);
  const box = (await menu.boundingBox())!;
  expect(box.x >= 0 && box.y >= 0 && box.x + box.width <= 200 && box.y + box.height <= 160, JSON.stringify(box)).toBe(true);
  await expect(menu).toHaveCSS("overscroll-behavior-y", "contain");
});

test("a greyed menu item and its shortcut are tertiary, secondary while active", async ({ page }) => {
  await open(page, "rows", 1280);
  await page.locator('[data-path="Other.md"]').click({ button: "right" });
  const menu = page.getByTestId("tree-context-menu");
  const token = (name: string) =>
    page.evaluate((n) => {
      const probe = document.body.appendChild(document.createElement("i"));
      probe.style.color = `var(${n})`;
      const colour = getComputedStyle(probe).color;
      probe.remove();
      return colour;
    }, name);
  const item = menu.locator('[data-item="rename"]');
  for (const part of [item, item.locator("[data-accel]")]) await expect(part).toHaveCSS("color", await token("--serat-text-tertiary"));
  await item.hover();
  for (const part of [item, item.locator("[data-accel]")]) await expect(part).toHaveCSS("color", await token("--serat-text-secondary"));
});

// #427: the browser has its own undo, which reaches the covered note from wherever the focus is. Real keys.
const noteText = (page: Page) => page.locator(".cm-content").evaluate((e) => e.textContent!.slice(0, 40));
const fromTree = (page: Page, name: string) => page.locator(`[data-path="${name}"]`).click();
const NOTE_COVERS = [
  {
    name: "the compare view",
    view: (page: Page) => page.getByTestId("external-compare"),
    raise: (page: Page) => page.getByRole("button", { name: "Compare" }).first().click(),
    lift: (page: Page) => page.getByTestId("compare-close").click(),
  },
  { name: "a viewer", view: (page: Page) => page.locator(".editor-column .cm-editor-host"), raise: (page: Page) => fromTree(page, "pic.png"), lift: (page: Page) => fromTree(page, "Note.md") },
  { name: "the online-only pane", view: (page: Page) => page.locator(".editor-column .cm-editor-host"), raise: (page: Page) => fromTree(page, "Far.md"), lift: (page: Page) => fromTree(page, "Note.md") },
];
for (const cover of NOTE_COVERS) {
  test(`with ${cover.name} over the note, undo and redo leave it alone`, async ({ page }) => {
    await open(page, "rows", 1280);
    await page.locator(".cm-content").focus();
    await page.keyboard.type("abc");
    const typed = await noteText(page);
    await cover.raise(page);
    if (cover.name === "the compare view") await expect(cover.view(page)).toBeVisible();
    else await expect(cover.view(page)).toBeHidden();
    await page.keyboard.press("Control+2");
    for (const key of ["Control+z", "Control+z", "Control+y", "Control+Shift+z"]) {
      await page.keyboard.press(key);
      await page.waitForTimeout(50);
      expect(await noteText(page), key).toBe(typed);
    }
    // A text field of its own still has its undo.
    await page.keyboard.press("Control+k");
    const palette = page.getByTestId("command-palette").locator("input");
    await page.keyboard.type("qq");
    await page.keyboard.press("Control+z");
    await expect(palette).not.toHaveValue("qq");
    await page.keyboard.press("Escape");
    await page.keyboard.press("Control+Shift+F");
    const search = page.locator("#pane-context input");
    await search.pressSequentially("zz");
    await page.keyboard.press("Control+z");
    await expect(search).not.toHaveValue("zz");
    expect(await noteText(page)).toBe(typed);

    await cover.lift(page);
    await expect(page.locator(".cm-content")).toBeVisible();
    await page.locator(".cm-content").focus();
    await page.keyboard.press("Control+z");
    await expect.poll(() => noteText(page), { message: "undo works again" }).not.toBe(typed);
  });
}

test("the palette stops greying when the compare view closes under it", async ({ page }) => {
  await open(page, "rows", 1280);
  await page.getByRole("button", { name: "Compare" }).first().click();
  await page.keyboard.press("Control+k");
  await page.keyboard.type("Undo");
  const row = page.locator(".overlay-row", { hasText: "Undo" }).first();
  await expect(row).toHaveClass(/unavailable/);
  // As when the conflict goes by itself: the view closes with the palette still up.
  await page.getByTestId("compare-close").dispatchEvent("click");
  await expect(page.getByTestId("external-compare")).toHaveCount(0);
  await expect(row).not.toHaveClass(/unavailable/);
});

// #428 (FR-EDT-01, NFR-REL-01; ADR-0016 §1): a note that starts with a byte order mark. Real keys, real caret: the
// patches the editor saves are applied here to the file as it was, as the backend would.
test("a note with a byte order mark keeps it first, and the caret has one stop at its start", async ({ page }) => {
  await serve(page, "bom", 1280);
  const first = page.locator(".cm-line").first();
  await expect(first).toContainText("Title");
  let file = "\uFEFF# Title\n\nbody\n";
  let applied = 0;
  /** The file once everything typed so far is saved. */
  const saved = async (): Promise<string> => {
    await page.keyboard.press("Control+s");
    await settled(page);
    const saves = await page.evaluate(() => ((window as any).__saves ?? []) as { patches: any[] }[]);
    for (const save of saves.slice(applied)) {
      const lines = file.split("\n");
      const offset = (at: { line: number; col: number }) => lines.slice(0, at.line).reduce((n, l) => n + l.length + 1, 0) + at.col;
      for (const p of [...save.patches].reverse()) file = file.slice(0, offset(p.from)) + p.insert + file.slice(offset(p.to));
    }
    applied = saves.length;
    return file;
  };
  const box = (await first.boundingBox())!;
  // Left of the first character, then each way there is to the start.
  await page.mouse.click(box.x + 1, box.y + box.height / 2);
  await page.keyboard.type("A");
  await expect.poll(saved).toBe("\uFEFFA# Title\n\nbody\n");
  for (const [keys, typed] of [[["Control+Home"], "B"], [["Home", "ArrowLeft"], "C"], [["Home", "ArrowLeft", "ArrowRight"], "D"]] as const) {
    for (const key of keys) await page.keyboard.press(key);
    await page.keyboard.type(typed);
  }
  // `D` is one ArrowRight from the start: after `C`, not before it.
  await expect.poll(saved).toBe("\uFEFFCDBA# Title\n\nbody\n");
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Backspace");
  await page.keyboard.press("Delete");
  await expect.poll(saved).toBe("\uFEFFDBA# Title\n\nbody\n");
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Control+x");
  await expect.poll(saved).toBe("\uFEFF");
  await page.keyboard.press("Control+v");
  await expect.poll(saved).toBe("\uFEFFDBA# Title\n\nbody\n");
  await page.keyboard.press("Control+a");
  await page.keyboard.type("Z");
  await expect.poll(saved).toBe("\uFEFFZ");
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+y");
  await expect.poll(saved).toBe("\uFEFFZ");
  // A line cut and copied whole, the first one: the mark neither goes with it nor comes back twice.
  await page.keyboard.press("Control+x");
  await expect.poll(saved).toBe("\uFEFF");
  await page.keyboard.press("Control+v");
  await page.keyboard.press("Control+v");
  const end = await saved();
  expect(end.startsWith("\uFEFF")).toBe(true);
  expect(end.lastIndexOf("\uFEFF")).toBe(0);
});

// #390 (FR-EDT-01, US-06; editor.md, "A refused vault switch": the caret stays): read-only takes the focus from the
// note in a real engine, which jsdom does not show. A cancelled switch gives it back, unless it has gone elsewhere.
test("a cancelled vault switch gives the note its focus back, and takes it from nothing else", async ({ page }) => {
  await serve(page, "bom", 1280);
  const first = page.locator(".cm-line").first();
  const content = page.locator(".cm-content");
  const emit = (event: string, attempt: number) =>
    page.evaluate(([name, n]) => (window as any).__emit(name, { vault_id: "v1", attempt: n, deadline_ms: 2000 }), [event, attempt] as const);
  await first.click();
  await page.keyboard.press("End");
  await emit("app://closing", 1);
  await expect(content).toHaveAttribute("contenteditable", "false");
  await expect.poll(() => page.evaluate(() => document.activeElement === document.body)).toBe(true);
  await emit("app://closing-cancelled", 1);
  await page.keyboard.type("x");
  await expect(first).toHaveText(/Titlex$/);
  await emit("app://closing", 2);
  await expect(content).toHaveAttribute("contenteditable", "false");
  const theme = page.locator(".theme-switch");
  await theme.focus();
  await emit("app://closing-cancelled", 2);
  await expect(content).toHaveAttribute("contenteditable", "true");
  await expect(theme).toBeFocused();
});

// #456 (FR-VLT-05, NFR-USE-02; external-change-notice.md, "A choice that cannot read the file"): the sentence goes
// under the buttons, and none of them moves when it comes.
for (const width of [1280, 400]) {
  test(`a choice that cannot read the file says so under the buttons, at ${width}px`, async ({ page }) => {
    await open(page, "all", width);
    await overlap(page);
    const boxes = () => Promise.all(["keep-mine", "take-theirs", "compare"].map((id) => page.getByTestId(id).boundingBox()));
    const before = await boxes();
    await page.getByTestId("keep-mine").click();
    const line = page.getByTestId("external-read-failed");
    await expect(line).toHaveText("Serat could not read the file on disk. Nothing was changed.");
    expect(await boxes()).toEqual(before);
    const box = (await line.boundingBox())!;
    expect(box.y).toBeGreaterThanOrEqual(Math.max(...before.map((b) => b!.y + b!.height)));
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(width);
  });
}

// #441 (FR-VLT-01, NFR-REL-01, NFR-USE-01; editor.md, "A switch that waits for a save"): a save that never returns,
// with real keys and real focus, in the smallest window the panes collapse in.
test("a switch that waits for a save says so, and *Stay* gives the caret back", async ({ page }) => {
  await serve(page, "hang", 400);
  const first = page.locator(".cm-line").first();
  await first.click();
  await page.keyboard.press("End");
  await page.keyboard.type("x");
  await page.keyboard.press("Control+k");
  await page.keyboard.type("Open vault");
  await page.keyboard.press("Enter");
  const panel = page.getByTestId("save-failure-panel");
  await expect(panel).toBeFocused();
  await expect(page.locator(".save-failure-short")).toHaveText("Still saving");
  const box = (await panel.boundingBox())!;
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(400);
  await page.keyboard.press("Tab");
  const stay = page.getByTestId("save-wait-stay");
  await expect(stay).toBeFocused();
  expect((await stay.boundingBox())!.height).toBeGreaterThanOrEqual(24);
  await page.keyboard.press("Enter");
  await expect(panel).toBeHidden();
  await page.keyboard.type("y");
  await expect(first).toHaveText("line 1xy");
});

// #422 (FR-EDT-01, FR-VLT-05, NFR-REL-01, NFR-USE-01): what the compare view covers takes no key, and closing the
// view gives the note its caret back. Real Tab order and real keys: jsdom does not know `inert`.
const noteLines = (page: Page) => page.locator(".cm-line").evaluateAll((lines) => lines.slice(0, 6).map((l) => l.textContent));
/** `note`, `notice` (the conflict card or its dot, under the view) or `elsewhere`. */
const focusIsIn = (page: Page) =>
  page.evaluate(() => {
    const at = document.activeElement;
    if (at?.closest(".cm-editor-host")) return "note";
    return at?.closest(".serat-external-notice, .serat-external-dot") ? "notice" : "elsewhere";
  });
/** An external change over the line typed in: the card, whose Compare offers Keep mine and Take theirs. */
const overlap = (page: Page) =>
  page.evaluate(() =>
    (window as any).__emit("note://external-change", {
      kind: "changed", vault_id: "v1", path: "Note.md", base_hash: "h1", new_hash: "h2", whole: false,
      edits: [{ from: { line: 0, col: 0 }, to: { line: 0, col: 4 }, insert: "THEIRS" }],
    }),
  );
const COMPARES = {
  "from the status strip": async (page: Page) => void (await page.getByTestId("blocked-compare").click()),
  "from the notice on the note": async (page: Page) => {
    await overlap(page);
    await page.getByTestId("compare").click();
  },
};
/** `line 3` with its first word selected. */
async function selectInNote(page: Page): Promise<void> {
  await page.locator(".cm-line").nth(2).click();
  await page.keyboard.press("Home");
  for (let i = 0; i < 4; i += 1) await page.keyboard.press("Shift+ArrowRight");
}

for (const [from, raise] of Object.entries(COMPARES)) {
  test(`compare ${from}: Tab, Shift+Tab, typing and paste never reach the note, and Esc gives the selection back`, async ({ page }) => {
    await open(page, "all", 1280);
    await selectInNote(page);
    await page.keyboard.press("Control+c"); // the clipboard holds `line`, for the pastes below
    await raise(page);
    const view = page.getByTestId("external-compare");
    await expect(view).toBeFocused();
    const before = await noteLines(page);
    for (const key of ["Tab", "Shift+Tab"]) {
      // Enough presses to go round the whole page from the view, so from every place in it.
      for (let i = 0; i < 45; i += 1) {
        await page.keyboard.press(key);
        expect(await focusIsIn(page), `${key} ${i}`).toBe("elsewhere");
        // Typed and pasted wherever that was; a field of its own may take it, the note never.
        if (!(await page.evaluate(() => document.activeElement?.matches("button, a, [role=treeitem], [role=tree]")))) {
          await page.keyboard.type("q");
          await page.keyboard.press("Control+v");
        }
      }
    }
    expect(await noteLines(page)).toEqual(before);
    await view.focus();
    await page.keyboard.press("Escape");
    await expect(view).toHaveCount(0);
    await expect(page.locator(".cm-editor-host")).not.toHaveAttribute("inert");
    await page.keyboard.type("Z");
    await expect.poll(async () => (await noteLines(page))[2]).toBe("Z 3");
  });
}

test("compare: Back to editor gives the caret back, and Take theirs leaves no cover either", async ({ page }) => {
  await open(page, "all", 1280);
  await page.locator(".cm-line").nth(2).click();
  await page.keyboard.press("End");
  await page.getByTestId("blocked-compare").click();
  await page.getByTestId("compare-close").click();
  await page.keyboard.type("Z");
  await expect.poll(async () => (await noteLines(page))[2]).toBe("line 3Z");
  await overlap(page);
  await page.getByTestId("compare").click();
  await page.getByTestId("compare-take-theirs").click();
  await expect(page.getByTestId("external-compare")).toHaveCount(0);
  await expect(page.locator(".cm-editor-host")).not.toHaveAttribute("inert");
  await page.keyboard.type("Y");
  await expect.poll(async () => (await noteLines(page)).join("\n")).toContain("Y");
});

for (const scheme of ["light", "dark"] as const) {
  test(`compare, ${scheme}: opened by key the view has a name and a focus ring inside its edge`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await open(page, "all", 1280);
    await page.getByTestId("blocked-compare").focus();
    await page.keyboard.press("Enter");
    const view = page.getByRole("region", { name: "Compare with the file on disk" });
    await expect(view).toBeFocused();
    await expect(view).toHaveCSS("outline-style", "solid");
    await expect(view).toHaveCSS("outline-width", "2px");
    await expect(view).toHaveCSS("outline-offset", "-2px");
  });
}

// #434 (FR-VLT-05, NFR-REL-01, NFR-USE-02; TC-264, TC-267): the file changes again under the compare view. What
// only a browser can tell: no header button moves, and each column keeps its scroll position, or its end.
test("compare: a change under the view moves no button, and Show newer text keeps each column's place", async ({ page }) => {
  await open(page, "all", 1280);
  await page.getByTestId("blocked-compare").click();
  const buttons = () => page.locator(".serat-compare-header button").evaluateAll((all) => all.map((b) => b.getBoundingClientRect().toJSON()));
  const columns = page.locator(".serat-compare-col");
  const places = () => columns.evaluateAll((all) => all.map((c) => c.scrollTop));
  await columns.evaluateAll((all) => all.forEach((c) => (c.scrollTop = 600)));
  const before = { buttons: await buttons(), places: await places() };
  expect(before.places).toEqual([600, 600]);
  const changeDisk = (base: string, hash: string, lines: number) =>
    page.evaluate(
      ({ base, hash, lines }) => {
        const w = window as any;
        w.__disk(hash, Array.from({ length: lines }, (_, i) => `newer ${i + 1}\n`).join(""));
        const at = { line: 70, col: 0 };
        w.__emit("note://external-change", {
          kind: "changed", vault_id: "v1", path: "Note.md", base_hash: base, new_hash: hash, whole: false,
          edits: [{ from: at, to: at, insert: "outside " }],
        });
      },
      { base, hash, lines },
    );
  await changeDisk("h1", "h5", 80);
  const show = page.getByTestId("compare-show-newer");
  await expect(show).toBeVisible();
  await expect(page.getByTestId("compare-status")).toHaveText("The file changed on disk again. This is the older text.");
  expect(await buttons()).toEqual(before.buttons);
  expect(await places()).toEqual(before.places);
  await show.focus();
  await page.keyboard.press("Enter");
  await expect(show).toHaveCount(0);
  await expect(page.getByTestId("external-compare")).toBeFocused();
  await expect(columns.first()).toContainText("newer 1");
  expect(await places()).toEqual(before.places);
  // Shorter than the place: the column goes to its end.
  await changeDisk("h5", "h6", 5);
  await show.click();
  await expect(show).toHaveCount(0);
  expect((await places())[0]).toBe(0);
});

// #398 (NFR-REL-01): CodeMirror draws widgets in its own measure step after a scroll. A widget that throws there
// left the view half built, and what was typed next was saved at another place in the note.
test("a block that cannot be drawn while scrolling: the keys still go in at the caret", async ({ page }) => {
  await open(page, "tables", 1280);
  await expect(page.locator(".serat-table-widget")).toHaveCount(1); // the far table is not drawn yet
  const run = (body: string) =>
    page.evaluate(
      `(() => { const view = document.querySelector(".cm-editor-host").shadowRoot.querySelector(".cm-content").cmTile.root.view; ${body} })()`,
    );
  await run(`const near = view.contentDOM.querySelector(".serat-table-widget");
    Object.getPrototypeOf(near.cmTile.widget).draw = () => { throw new Error("stub, #398"); };
    view.focus(); view.dispatch({ selection: { anchor: 0 } });`);
  await run(`view.scrollDOM.scrollTop = view.lineBlockAt(view.state.doc.toString().indexOf("far")).top - 100;`);
  await expect(page.locator(".serat-undrawn")).toContainText("| far | y |");
  const first = await run(`return view.state.doc.line(1).text;`);
  await page.keyboard.type("ZQXW");
  expect(await run(`return view.state.doc.line(1).text;`)).toBe(`ZQXW${first}`);
  await expect(page.getByTestId("plain-text-note")).toHaveCount(0);
});

// #398 (NFR-REL-01), joined to #439: a link of a table is drawn in the measure step too. A hint that throws costs
// the hint (#440); anything else thrown by the link costs the table, which shows its source.
for (const [what, property] of [["hint", "title"], ["link", "draggable"]] as const) {
  test(`a ${what} that throws in a table drawn on scroll: typed keys are saved at the caret`, async ({ page }) => {
    await serve(page, "hint", 1280);
    await expect(page.locator(".serat-table-widget")).toHaveCount(1); // the far table is not drawn yet
    const run = (body: string) =>
      page.evaluate(
        `(() => { const view = document.querySelector(".cm-editor-host").shadowRoot.querySelector(".cm-content").cmTile.root.view; ${body} })()`,
      );
    await page.evaluate(
      (name) =>
        Object.defineProperty(HTMLAnchorElement.prototype, name, {
          configurable: true,
          get: () => "",
          set() {
            throw new Error("stub, #398");
          },
        }),
      property,
    );
    await run(`view.focus(); view.dispatch({ selection: { anchor: 0 } });`);
    await run(`view.scrollDOM.scrollTop = view.lineBlockAt(view.state.doc.toString().indexOf("hint.example")).top - 100;`);
    if (what === "link") await expect(page.locator(".serat-undrawn")).toContainText("| [w](https://hint.example/) | y |");
    else await expect(page.locator(".serat-table-widget a", { hasText: "w" })).toBeVisible();
    await page.keyboard.type("ZQXW");
    expect(await run(`return view.state.doc.line(1).text;`)).toBe("ZQXWfirst");
    const inserted = () =>
      page.evaluate(() =>
        ((window as any).__saves ?? []).flatMap((s: { patches: { from: { line: number; col: number }; insert: string }[] }) =>
          s.patches.map((p) => `${p.from.line}:${p.from.col} ${p.insert}`),
        ),
      );
    await expect.poll(inserted, { timeout: 10_000 }).toEqual(["0:0 ZQXW"]);
  });
}

// #460 (NFR-REL-01, FR-EDT-01): composing over a selection that runs from a table's row into the text below it.
// With @codemirror/view 6.43.11 the composition's first letter was left in the text and saved; 6.43.15 deletes the
// selection first.
test("composing over a selection from inside a table: only the committed text is saved, and one undo takes it back", async ({ page }) => {
  await serve(page, "ime", 1280);
  await expect(page.locator(".serat-table-widget")).toHaveCount(1);
  const run = (body: string) =>
    page.evaluate(
      `(() => { const view = document.querySelector(".cm-editor-host").shadowRoot.querySelector(".cm-content").cmTile.root.view; ${body} })()`,
    );
  const original = (await run(`return view.state.doc.toString();`)) as string;
  const expected = "first line\n\n| a | b |\n| - | - |\n\u6f22st line\n";
  await run(`view.focus(); const text = view.state.doc.toString();
    view.dispatch({ selection: { anchor: text.indexOf("| x"), head: text.indexOf("last") + 2 } });`);
  const input = await page.context().newCDPSession(page);
  await input.send("Input.imeSetComposition", { text: "k", selectionStart: 1, selectionEnd: 1 });
  await input.send("Input.insertText", { text: "\u6f22" });
  expect(await run(`return view.state.doc.toString();`)).toBe(expected);

  /** The text on disk after each save so far. */
  const written = async () => {
    const saves = (await page.evaluate(() => (window as any).__saves ?? [])) as {
      patches: { from: { line: number; col: number }; to: { line: number; col: number }; insert: string }[];
    }[];
    let text = original;
    return saves.map(({ patches }) => {
      const lines = text.split("\n");
      const offset = (at: { line: number; col: number }) => lines.slice(0, at.line).join("\n").length + (at.line ? 1 : 0) + at.col;
      for (const patch of [...patches].reverse()) text = text.slice(0, offset(patch.from)) + patch.insert + text.slice(offset(patch.to));
      return text;
    });
  };
  await expect.poll(written, { timeout: 10_000 }).toEqual([expected]);

  await page.keyboard.press("Control+z");
  expect(await run(`return view.state.doc.toString();`)).toBe(original);
  await expect.poll(written, { timeout: 10_000 }).toEqual([expected, original]);
});

// "Search is behind" (#423; index-state-copy.md), TC-232: the item in the crowded strip and below the compact width.
const fallBehind = async (page: Page, behind: string | null = "locked") => {
  await page.evaluate((cause) => (window as any).__emit("index://status", { ...(window as any).__status, behind: cause }), behind);
  await settled(page);
};
/** The not-saved lines that stand: their words and widths. */
const allNotSaved = (page: Page) =>
  page.locator(".statusbar .save-failure, .statusbar .save-blocked").evaluateAll((lines) =>
    lines.map((e) => ({ words: e.textContent, width: e.getBoundingClientRect().width })),
  );
const uncut = (page: Page, selector: string) => page.locator(selector).evaluate((e) => e.scrollWidth <= e.clientWidth);

// A save that is waited for counts as a `not saved` line (#441, #423): both short forms show whole at 400px.
test("search behind beside a save that is waited for: `Still saving` and `Search behind` are both whole at 400px", async ({ page }) => {
  await serve(page, "hang", 400);
  await page.locator(".cm-line").first().click();
  await page.keyboard.type("x");
  await page.keyboard.press("Control+k");
  await page.keyboard.type("Open vault");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("save-failure-panel")).toBeVisible();
  await page.keyboard.press("Escape");
  await fallBehind(page);
  await expect(page.locator(".save-failure-short")).toHaveText("Still saving");
  await expect(page.locator(".index-behind .index-off-short")).toHaveText("Search behind");
  for (const part of [".save-failure-short", ".index-behind .index-off-short"]) {
    await expect(page.locator(part)).toBeVisible();
    expect(await uncut(page, part), part).toBe(true);
    const box = (await page.locator(part).boundingBox())!;
    expect(box.x, part).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width, part).toBeLessThanOrEqual(400);
  }
});

// `clean`: nothing unsaved, the full words. `notsaved` and `all` (changed on disk): "Search behind" at every width.
for (const scenario of ["clean", "notsaved", "all"] as const) {
  test(`search behind: the item is never cut and takes nothing from a not-saved line (${scenario})`, async ({ page }) => {
    await open(page, scenario, 1280);
    const toggle = page.getByTestId("behind-toggle");
    for (const width of [1400, 1280, 1200, 1162, 1000, 720, 719, 640, 400, 240]) {
      const at = `at ${width}`;
      await fallBehind(page, null);
      await resize(page, width);
      const before = await allNotSaved(page);
      expect(before.length > 0, at).toBe(scenario !== "clean");
      // Without the item: below the narrowest window the app is laid out for, some of the strip is outside anyway.
      const wrong = (await strip(page)).wrong;
      await fallBehind(page);
      await expect(page.getByTestId("index-state"), at).toHaveCount(0);
      expect((await strip(page)).wrong, at).toEqual(wrong);
      if (width > 240) expect(wrong, at).toEqual([]);
      const after = await allNotSaved(page);
      expect(after.map((l) => l.words), at).toEqual(before.map((l) => l.words));
      after.forEach((line, i) => expect(line.width, `${at}: ${line.words}`).toBeGreaterThanOrEqual(before[i].width - 0.5));
      const short = scenario !== "clean" || width < 720;
      await expect(toggle).toHaveAccessibleName(short ? "Search behind" : "Search is behind What to do");
      await expect(toggle).toHaveAccessibleDescription("Search may miss some changes");
      await expect(toggle).toHaveAttribute("title", /^Search may miss some changes/);
      for (const part of short ? [".index-off-short"] : [".index-off-words", ".index-off-what"]) {
        expect(await uncut(page, `.index-behind ${part}`), `${at} ${part}`).toBe(true);
      }
      await expect(page.locator(`.index-behind ${short ? ".index-off-short" : ".index-off-what"}`)).toHaveCSS("text-decoration-line", "underline");
    }
  });
}

for (const [width, height] of [[1280, 720], ...SMALL] as const) {
  test(`search behind, ${width}x${height}: the panel is inside the window, by key, and follows a resize`, async ({ page }) => {
    await open(page, "notsaved", width);
    await resize(page, width, height);
    await fallBehind(page, "read_only");
    const toggle = page.getByTestId("behind-toggle");
    const panel = page.getByTestId("behind-panel");
    // TC-238: in the index state's place in the Tab order.
    await expect(page.locator(".statusbar button").first()).toHaveAttribute("data-testid", "behind-toggle");
    for (const key of ["Enter", "Space"]) {
      await toggle.focus();
      await page.keyboard.press(key);
      await expect.poll(() => inside(page, "behind-panel", "behind-toggle"), { message: key }).toEqual([]);
      await expect(panel).toHaveRole("dialog");
      await expect(panel).toHaveAccessibleName("Search may miss some changes");
      await page.keyboard.press("Escape");
      await expect(panel).toBeHidden();
      await expect(toggle).toBeFocused();
    }
    await toggle.click();
    if (await panel.evaluate((e) => e.scrollHeight > e.clientHeight)) await scrollsTo(page, "behind-panel", "#behind-panel p:last-child");
    for (const next of [1280, 720, 719, 400, width]) {
      await resize(page, next, height);
      await expect.poll(() => inside(page, "behind-panel", "behind-toggle"), { message: `at ${next}` }).toEqual([]);
    }
  });
}

// TC-232 at every width, not a list (index-state-copy.md, "Beside the other facts"): while a not-saved line stands,
// the item is as wide as the index state it took the place of, so no line is narrower for it. An evaluate cannot
// resize the window, so the strip is given each width, in a viewport on each side of the 719px media query.
interface Misses {
  widths: number;
  wrong: string[];
}

const sweep = (page: Page, from: number, to: number): Promise<Misses> =>
  page.evaluate(
    async ([from, to]) => {
      const w = window as any;
      const bar = document.querySelector<HTMLElement>(".statusbar")!;
      const vault = (document.querySelector("#app") as any).__vue_app__.config.globalProperties.$pinia._s.get("vault");
      const tick = () => new Promise((done) => setTimeout(done, 0));
      const put = async (notes: number, behind: string | null) => {
        w.__emit("index://status", { ...w.__status, state: { kind: "ready", note_count: notes }, behind });
        await tick();
      };
      const width = (selector: string) => bar.querySelector(selector)?.getBoundingClientRect().width ?? 0;
      const read = () => ({
        place: width(".index") || width(".index-behind"),
        lines: [...bar.querySelectorAll(".save-failure, .save-blocked")].map((e) => e.getBoundingClientRect().width),
        height: bar.getBoundingClientRect().height,
      });
      const wrong: string[] = [];
      let widths = 0;
      for (const notes of [1, 12, 20000]) {
        for (const message of [vault.marksText as string, ""]) {
          vault.setMark(message);
          await put(notes, null);
          const before = [];
          for (let px = from; px <= to; px++) {
            bar.style.width = `${px}px`;
            before.push(read());
          }
          await put(notes, "locked");
          const item = bar.querySelector<HTMLElement>(".index-behind")!;
          const button = item.querySelector("button")!;
          const words = item.querySelector<HTMLElement>(".index-off-short")!;
          for (let px = from; px <= to; px++) {
            bar.style.width = `${px}px`;
            const was = before[px - from];
            const now = read();
            widths += 1;
            const at = `${px}px, ${notes} notes, ${message ? "a" : "no"} message`;
            if (was.lines.length === 0 || now.lines.length !== was.lines.length) wrong.push(`${at}: lines ${was.lines} -> ${now.lines}`);
            if (now.lines.some((line, i) => line < was.lines[i] - 0.5)) wrong.push(`${at}: narrower ${was.lines} -> ${now.lines}`);
            if (Math.abs(now.place - was.place) > 0.5) wrong.push(`${at}: place ${was.place} -> ${now.place}`);
            if (now.height !== was.height) wrong.push(`${at}: height ${was.height} -> ${now.height}`);
            const r = button.getBoundingClientRect();
            if (words.scrollWidth > words.clientWidth || r.right > item.getBoundingClientRect().right + 0.5) wrong.push(`${at}: the item is cut`);
            if (r.height < 23.9 || r.width < 23.9) wrong.push(`${at}: target ${r.width}x${r.height}`);
          }
        }
      }
      bar.style.width = "";
      return { widths, wrong: [...wrong.slice(0, 8), ...(wrong.length > 8 ? [`and ${wrong.length - 8} more`] : [])] };
    },
    [from, to],
  );

for (const scenario of ["notsaved", "all", "unread"] as const) {
  test(`search behind, every width: no not-saved line is narrower for it (${scenario})`, async ({ page }) => {
    await open(page, scenario, 1500);
    expect(await sweep(page, 720, 1500)).toEqual({ widths: 781 * 6, wrong: [] });
    await resize(page, 719);
    expect(await sweep(page, 230, 719)).toEqual({ widths: 490 * 6, wrong: [] });
  });
}
