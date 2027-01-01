// Following a link with a real mouse (tasks #439, #440; editor.md, "Following a link"; FR-EDT-02, FR-EDT-03,
// FR-NAV-04, NFR-SEC-01). jsdom lays nothing out, so where the pointer is, a drag, a double click and the
// cursor's shape are only seen here: the built bundle (crates/serat-app/webview) in Chromium under the app's
// CSP, against a mocked backend. It says nothing of WebKitGTK or WebView2.
import { test, expect, type Locator, type Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const APP = path.join(path.dirname(fileURLToPath(import.meta.url)), "../../../crates/serat-app");
const DIST = path.join(APP, "webview");
const CSP = JSON.parse(fs.readFileSync(path.join(APP, "tauri.conf.json"), "utf8")).app.security.csp as string;
const ORIGIN = "http://serat.test";

const HOME = [
  "# Home", "",
  "to [[Target#Risks]] and [[Target]] end", "",
  "to [[Nobody]] here", "",
  "| a | b |", "|---|---|", "| [[Target#^abc]] | plain |", "| [[Target\\|the alias]] | two |", "| **bold** *it* ~~gone~~ ==hi== `code` | three |", "",
  "> [!note] Title [[Target]]", "> body [[Target#Risks]] here", "",
  "see [site](https://b\u00FCcher.example/a) <mailto:a@example.com> https://bare.example/x end", "",
  "| web |", "|---|", "| https://cell.example/t |", "",
  "last",
].join("\n");
const TARGET = [
  "# Target", "",
  ...Array.from({ length: 60 }, (_, i) => `line ${i}\n`),
  "## Risks", "", "a paragraph ^abc", "", "tail",
].join("\n");

/** Runs in the page before the bundle. */
function mock(files: Record<string, string>): void {
  const w = window as any;
  w.__SERAT_BOOT__ = { vault: "/demo", vault_id: "v1", open: "Home.md", settings_problems: [] };
  w.__opened = [];
  let id = 0;
  const callbacks: Record<number, (event: unknown) => void> = {};
  const listeners: Record<string, number[]> = {};
  w.__emit = (event: string, payload: unknown) => (listeners[event] ?? []).forEach((n) => callbacks[n]({ event, id: 0, payload }));
  // The split preview (FR-EDT-10), with notes of the test's own (#452).
  const split = JSON.parse(sessionStorage.getItem("split") ?? "null") as Record<string, string> | null;
  // As `split` without the split preview: notes of the test's own in the live view.
  Object.assign(files, split, JSON.parse(sessionStorage.getItem("notes") ?? "null") as Record<string, string> | null);
  w.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback: (callback: (event: unknown) => void) => {
      callbacks[++id] = callback;
      return id;
    },
    unregisterCallback() {},
    convertFileSrc: (file: string) => file,
    invoke: async (command: string, raw: any) => {
      const args = raw?.args ?? raw;
      if (command === "plugin:event|listen") {
        (listeners[args.event] ??= []).push(args.handler);
        return ++id;
      }
      if (split && command === "get_ui_settings") return { live_preview: false, keybindings: [] };
      if (command === "asset_info") return { path: args.path, mime: "image/png", bytes: 5, viewable: true, sidecar_path: null, local: true };
      if (command === "read_file") return { path: args.path, text: files[args.path], hash: `h${args.path}` };
      if (command === "resolve_links") {
        // Pictures written `![alt](address)` (#459): `ok.png` is the one file there is.
        w.__addresses = [...(w.__addresses ?? []), ...(args.addresses ?? [])];
        const pictures = (args.addresses ?? []).map((address: string) => ({ target: address, path: address === "ok.png" ? "pics/ok.png" : null, subpath_found: null, via: "index" }));
        const links = args.targets.map((target: string) => {
          const note = target.split(/[#^]/)[0];
          // Pictures are found once the index is ready; `late.png` stands for a file it has not seen yet.
          if (note.endsWith(".png")) {
            const known = note !== "late.png" || w.__indexed;
            return { target, path: known ? `pics/${note}` : null, subpath_found: null, via: known ? "index" : "tree" };
          }
          const to = note === "" ? args.source_path : files[`${note}.md`] !== undefined ? `${note}.md` : null;
          return { target, path: to, subpath_found: /[#^]/.test(target) && to ? true : null, via: "index" };
        });
        return [...links, ...pictures];
      }
      if (command === "plugin:opener|open_url") {
        w.__opened.push(raw.url);
        return null;
      }
      if (command === "index_status") return { vault_id: "v1", state: { kind: "ready", note_count: 2 } };
      if (command.startsWith("mark_")) return 1;
      if (["note_opened", "note_closed", "set_live_preview"].includes(command)) return null;
      return new Promise(() => {});
    },
  };
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
}

const errors: string[] = [];

test.beforeEach(async ({ page }) => {
  errors.length = 0;
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (/Content Security|Refused to/.test(m.text())) errors.push(m.text());
  });
  await page.route(`${ORIGIN}/**`, async (route) => {
    const name = new URL(route.request().url()).pathname.slice(1) || "index.html";
    if (name === "mock.js") {
      const body = `(${mock.toString()})(${JSON.stringify({ "Home.md": HOME, "Target.md": TARGET })})`;
      return route.fulfill({ contentType: "text/javascript; charset=utf-8", body });
    }
    const file = path.join(DIST, name);
    if (name === "index.html") {
      const body = fs.readFileSync(file, "utf8").replace("<head>", '<head><script src="/mock.js"></script>');
      return route.fulfill({ contentType: "text/html", body, headers: { "content-security-policy": CSP } });
    }
    return route.fulfill({ path: file, headers: { "content-security-policy": CSP } });
  });
  await page.goto(`${ORIGIN}/index.html`);
  // Resolved: the links have been answered.
  await expect(page.locator(".cm-content .serat-link-resolved").first()).toBeVisible();
});

test.afterEach(() => {
  expect(errors).toEqual([]);
});

const state = (page: Page) =>
  page.evaluate(() => {
    const content = document.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-content") as any;
    const view = content.cmTile.root.view;
    const { doc, selection } = view.state;
    return {
      note: doc.line(1).text as string,
      line: doc.lineAt(selection.main.head).text as string,
      selected: view.state.sliceDoc(selection.main.from, selection.main.to) as string,
      domSelected: String(getSelection()),
      focus: view.hasFocus as boolean,
      url: location.href,
    };
  });
const link = (page: Page, text: string) => page.locator(".cm-line .serat-wikilink").filter({ hasText: text }).first();
const box = async (at: Locator) => (await at.boundingBox())!;
const marks = (page: Page) => page.locator(".statusbar .marks");
/** Clicks in the margin of the line holding `text`, which reveals it. */
const reveal = (page: Page, text: string) => page.locator(".cm-line").filter({ hasText: text }).first().click({ position: { x: 2, y: 8 } });

test("a click on a drawn link opens at the heading, with the caret and a mark there", async ({ page }) => {
  await link(page, "Target#Risks").click();
  await expect.poll(async () => (await state(page)).note).toBe("# Target");
  const now = await state(page);
  expect(now.line).toBe("## Risks");
  expect(now.focus).toBe(true);
  expect(now.url).toBe(`${ORIGIN}/index.html`);
  await expect(page.locator(".cm-line.serat-arrival")).toContainText("Risks");
  await expect(page.locator(".cm-line.serat-arrival")).toHaveCount(0);
});

test("Ctrl+click opens, drawn or raw; a click on a raw link places the caret", async ({ page }) => {
  await reveal(page, "end");
  await link(page, "Target").click();
  await page.waitForTimeout(400);
  expect((await state(page)).note).toBe("# Home");
  expect((await state(page)).line).toContain("[[Target]]");
  await link(page, "Target#Risks").click({ modifiers: ["Control"] });
  await expect.poll(async () => (await state(page)).line).toBe("## Risks");
});

test("a drag selects from the press point and opens nothing", async ({ page }) => {
  for (const from of [link(page, "Target#Risks"), page.locator("table a").first()]) {
    const at = await box(from);
    await page.mouse.move(at.x + 4, at.y + at.height / 2);
    await page.mouse.down();
    await page.mouse.move(at.x + 80, at.y + at.height / 2 + 2, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(400);
    const now = await state(page);
    expect(now.note).toBe("# Home");
    expect(now.selected.length).toBeGreaterThan(0);
  }
});

test("a double click opens once and selects nothing in what has opened", async ({ page }) => {
  const at = await box(link(page, "Target"));
  await page.mouse.dblclick(at.x + at.width / 2, at.y + at.height / 2, { delay: 30 });
  await expect.poll(async () => (await state(page)).note).toBe("# Target");
  await page.waitForTimeout(300);
  const now = await state(page);
  expect(now.selected).toBe("");
  expect(now.domSelected).toBe("");
});

test("past a line's end is no link; a link to nothing takes the caret and is said", async ({ page }) => {
  const at = await box(link(page, "Target"));
  await page.mouse.click(at.x + at.width + 200, at.y + at.height / 2);
  await page.waitForTimeout(400);
  expect((await state(page)).note).toBe("# Home");
  await reveal(page, "last");
  await link(page, "Nobody").click();
  await expect(marks(page)).toHaveText("no note named \u201CNobody\u201D");
  expect((await state(page)).line).toBe("to [[Nobody]] here");
});

for (const [name, selector, line] of [
  ["a table cell", "table a", "a paragraph ^abc"],
  ["a callout's body", ".serat-callout-body a", "## Risks"],
  ["a callout's title", ".serat-callout-title a", "# Target"],
]) {
  test(`${name}: a click on the link opens it`, async ({ page }) => {
    await page.locator(selector).first().click();
    await expect.poll(async () => (await state(page)).note).toBe("# Target");
    expect((await state(page)).line).toBe(line);
  });
}

test("in a widget, a click elsewhere reveals the source and Shift+click opens nothing", async ({ page }) => {
  await page.locator("table a").first().click({ modifiers: ["Shift"] });
  await page.waitForTimeout(400);
  expect((await state(page)).note).toBe("# Home");
  await reveal(page, "last");
  await page.locator(".serat-table-widget td").nth(1).click();
  await expect(page.locator(".serat-table-widget").filter({ hasText: "plain" })).toHaveCount(0);
  expect((await state(page)).note).toBe("# Home");
});

test("hover: the path and the pointer; a raw link has the text cursor until Ctrl is held", async ({ page }) => {
  const look = async () => {
    const at = await box(link(page, "Target#Risks"));
    return page.evaluate(([x, y]) => {
      const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
      return {
        title: (root.querySelector(".cm-editor") as HTMLElement).title,
        cursor: getComputedStyle(root.elementFromPoint(x, y)!).cursor,
      };
    }, [at.x + at.width / 2, at.y + at.height / 2]);
  };
  await link(page, "Target#Risks").hover();
  await expect.poll(look).toEqual({ title: "Target.md \u203A Risks", cursor: "pointer" });
  await reveal(page, "end");
  await link(page, "Target#Risks").hover();
  await expect.poll(async () => (await look()).title).toBe("Target.md \u203A Risks\nCtrl+click to open");
  expect(["auto", "text"]).toContain((await look()).cursor);
  await page.keyboard.down("Control");
  await expect.poll(async () => (await look()).cursor).toBe("pointer");
  await page.keyboard.up("Control");
});

test("the split preview: a click opens, and the webview does not navigate", async ({ page }) => {
  await page.keyboard.press("Control+Shift+M");
  await page.locator(".serat-preview a").filter({ hasText: "Target#Risks" }).first().click();
  await expect.poll(async () => (await state(page)).line).toBe("## Risks");
  await expect(page.locator(".serat-preview h2", { hasText: "Risks" })).toBeInViewport();
  expect((await state(page)).url).toBe(`${ORIGIN}/index.html`);
});

const opened = (page: Page) => page.evaluate(() => (window as any).__opened as string[]);
const written = (page: Page, text: string) => page.locator(".cm-line .serat-md-link, .cm-line .serat-bare-link").filter({ hasText: text }).last();

test("web and email links: hover shows the address, a click hands over that string and changes nothing", async ({ page }) => {
  await written(page, "site").hover();
  const title = () =>
    page.evaluate(() => (document.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-editor") as HTMLElement).title);
  await expect.poll(title).toBe("Opens in your browser: https://xn--bcher-kva.example/a");
  expect(await opened(page)).toEqual([]);
  await written(page, "site").click();
  await written(page, "a@example.com").click();
  await written(page, "bare.example").click();
  await page.locator("table a").filter({ hasText: "cell.example" }).click();
  await expect
    .poll(() => opened(page))
    .toEqual(["https://xn--bcher-kva.example/a", "mailto:a@example.com", "https://bare.example/x", "https://cell.example/t"]);
  const now = await state(page);
  expect(now.note).toBe("# Home");
  expect(now.line).toBe("# Home");
  expect(now.url).toBe(`${ORIGIN}/index.html`);
});

test("a bare address is drawn as a link", async ({ page }) => {
  await expect(written(page, "bare.example")).toHaveCSS("text-decoration-line", "underline");
});

test("the split preview: a web link opens by click and by keyboard, shows its address when focused", async ({ page }) => {
  await page.keyboard.press("Control+Shift+M");
  const site = page.locator(".serat-preview a").filter({ hasText: "site" });
  await expect(site).toHaveAttribute("title", "Opens in your browser: https://xn--bcher-kva.example/a");
  await site.click();
  // Tab from the link before it, so that the focus is the keyboard's.
  await site.focus();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Shift+Tab");
  await expect(marks(page)).toHaveText("opens https://xn--bcher-kva.example/a");
  await page.keyboard.press("Enter");
  await site.click({ modifiers: ["Control"] });
  await site.click({ modifiers: ["Shift"] });
  await site.click({ button: "middle" });
  await expect.poll(() => opened(page)).toEqual(Array(3).fill("https://xn--bcher-kva.example/a"));
  expect(page.context().pages()).toHaveLength(1);
  expect((await state(page)).url).toBe(`${ORIGIN}/index.html`);
});

test("an aliased link in a table is named by its alias and opens its note", async ({ page }) => {
  const aliased = page.locator("table a", { hasText: "the alias" });
  await expect(aliased).toHaveText("the alias");
  await expect(aliased).toHaveAttribute("title", "Target.md");
  await aliased.click();
  await expect.poll(async () => (await state(page)).note).toBe("# Target");
});

// Task #448 (FR-EDT-02): what a paragraph shows as formatted, a drawn table does too (livePreview.css).
test("inline formatting is drawn in a table cell", async ({ page }) => {
  const cell = page.locator("table td", { hasText: "bold" });
  await expect(cell).toHaveText("bold it gone hi code");
  await expect(cell.locator("strong")).toHaveCSS("font-weight", "700");
  await expect(cell.locator("em")).toHaveCSS("font-style", "italic");
  await expect(cell.locator("del")).toHaveCSS("text-decoration-line", "line-through");
  const plain = await cell.evaluate((el) => getComputedStyle(el).fontFamily);
  await expect(cell.locator("code")).not.toHaveCSS("font-family", plain);
  await expect(cell.locator("mark")).not.toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
});

// Task #457: an address in a link's label is its text, not syntax to hide, and the link goes to its destination.
test("a link labelled with an address is drawn and opens its destination", async ({ page }) => {
  await page.evaluate(() => {
    const view = (document.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-content") as any).cmTile.root.view;
    const insert = "para [www.para.example](https://dest.example/p) end\n\n- [www.list.example](https://dest.example/l)\n\n## [www.head.example](https://dest.example/h)\n\nrest\n\n";
    view.dispatch({ changes: { from: view.state.doc.line(3).from, insert }, selection: { anchor: 0 } });
  });
  for (const [name, address] of [["para", "p"], ["list", "l"], ["head", "h"]]) {
    const label = page.locator(".cm-line .serat-url", { hasText: `www.${name}.example` });
    await expect(label).toBeVisible();
    await expect(page.locator(".cm-line", { hasText: `www.${name}.example` })).not.toContainText("dest.example");
    await label.click();
    await expect.poll(async () => (await page.evaluate(() => (window as any).__opened as string[])).at(-1)).toBe(`https://dest.example/${address}`);
  }
});

// Task #458 (editor.md, "Large tables"; NFR-PRF-02, NFR-USE-01): jsdom lays nothing out, so which rows stand in
// view, the held columns and the reader's place are only seen here.
test.describe("large tables", () => {
  /** Every seventh row wraps over several lines, and the longest cell is near the end: estimates are wrong. */
  const rows = (count: number) =>
    Array.from({ length: count }, (_, i) =>
      i === count - 5
        ? `| r${i} | ${"the longest cell of all ".repeat(8)} | [[Target]] |`
        : `| r${i} | ${i % 7 === 3 ? "words that wrap ".repeat(6) : `**b${i}**`} | [[Target\\|n${i}]] |`,
    );

  async function show(page: Page, count: number): Promise<Locator> {
    await page.evaluate((note) => {
      const view = (document.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-content") as any).cmTile.root.view;
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: note }, selection: { anchor: 0 }, scrollIntoView: true });
    }, ["above", "", "| a | b | c |", "|---|---|---|", ...rows(count), "", "below", "", ...Array.from({ length: 40 }, (_, i) => `after ${i}\n`)].join("\n"));
    const table = page.locator("table.serat-table-widget");
    await expect(table.locator("tbody tr:not(.serat-table-spacer) td").first()).toBeAttached();
    return table;
  }

  /** Scrolls by `by` and, two frames later, says where each drawn row and column stands. */
  const scroll = (page: Page, by: number) =>
    page.evaluate(async (by) => {
      const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
      const scroller = root.querySelector(".cm-scroller")!;
      const read = () => {
        const edge = scroller.getBoundingClientRect();
        const table = root.querySelector("table.serat-table-widget");
        const drawn = [...(table?.querySelectorAll("tbody tr[aria-rowindex]") ?? [])].map((tr) => {
          const box = tr.getBoundingClientRect();
          return { row: Number(tr.getAttribute("aria-rowindex")), top: box.top - edge.top, bottom: box.bottom - edge.top };
        });
        const columns = [...(table?.querySelectorAll("thead th") ?? [])].map((th) => th.getBoundingClientRect().left + "+" + th.getBoundingClientRect().width);
        const lines = [...root.querySelectorAll(".cm-line")].map((line) => ({ text: line.textContent!, top: line.getBoundingClientRect().top - edge.top }));
        return { drawn, lines: lines.filter((l) => l.text !== ""), columns: columns.join(" "), height: edge.height, at: scroller.scrollTop };
      };
      const before = read();
      scroller.scrollTop += by;
      const asked = scroller.scrollTop - before.at;
      for (let i = 0; i < 3; i += 1) await new Promise((r) => requestAnimationFrame(r));
      return { before, after: read(), asked };
    }, by);

  for (const from of ["start", "end"] as const) {
    // From the end, the rows above have never been drawn: every height there is an estimate.
    test(`only the rows near the view are drawn, and from the ${from} scrolling moves neither a column nor the place read`, async ({ page }) => {
      const table = await show(page, 500);
      await expect(table).toHaveAttribute("aria-rowcount", "501");
      const by = from === "start" ? 300 : -300;
      if (from === "end") await scroll(page, 1e7);
      const columns = (await scroll(page, 0)).after.columns;
      let seen = 0;
      // Every step is smaller than the view.
      for (let step = 0; step < 200; step += 1) {
        const { before, after, asked } = await scroll(page, by);
        expect(after.drawn.length).toBeLessThan(60);
        if (after.columns) expect(columns === "" || after.columns === columns).toBe(true);
        const inView = after.drawn.filter((r) => r.bottom > 0 && r.top < after.height);
        // No blank where rows belong.
        if (inView.length) expect(inView.every((r, i) => i === 0 || r.row === inView[i - 1]!.row + 1)).toBe(true);
        // A row in view before and after moved by what was scrolled and nothing else.
        const stayed = before.drawn.find((r) => r.top >= 0 && r.top < before.height && after.drawn.some((a) => a.row === r.row));
        if (stayed) {
          seen += 1;
          expect(Math.abs(after.drawn.find((a) => a.row === stayed.row)!.top - (stayed.top - asked))).toBeLessThan(2);
        }
        // So did a line of text below the table, where one was being read.
        const line = before.lines.find((l) => l.text.startsWith("after ") && l.top >= 0 && l.top < before.height - 300);
        const now = line && after.lines.find((l) => l.text === line.text);
        if (line && now) expect(Math.abs(now.top - (line.top - asked))).toBeLessThan(2);
        const last = after.drawn.find((r) => r.row === (from === "start" ? 501 : 2));
        if (asked === 0 || (last && last.top >= 0 && last.bottom <= after.height)) break;
      }
      await expect(table.locator(`tr[aria-rowindex="${from === "start" ? 501 : 2}"]`)).toBeVisible();
      expect(seen).toBeGreaterThan(20);
    });
  }

  test("a jump shows the rows there, and a table of 100 rows is drawn whole", async ({ page }) => {
    await show(page, 500);
    const { after } = await scroll(page, 9000);
    expect(after.drawn.some((r) => r.top >= 0 && r.top < after.height)).toBe(true);
    const whole = await show(page, 100);
    await expect(whole.locator("tbody tr")).toHaveCount(100);
    await expect((await show(page, 101)).locator(".serat-table-spacer")).not.toHaveCount(0);
  });

  test("the columns are taken again when the editor's width changes, and the editor narrows with the window", async ({ page }) => {
    await show(page, 500);
    // Widths only: a column's place moves with the side panels whether or not it was taken again.
    const widths = () =>
      page.evaluate(() => {
        const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
        const columns = [...root.querySelectorAll("table.serat-table-widget thead th")].map((th) => Math.round(th.getBoundingClientRect().width));
        return { columns: columns.join(" "), sum: columns.reduce((a, b) => a + b, 0), text: root.querySelector(".cm-content")!.clientWidth };
      });
    const wide = await widths();
    await page.setViewportSize({ width: 1000, height: 700 });
    await expect.poll(async () => (await widths()).columns).not.toBe(wide.columns);
    const narrow = await widths();
    expect(narrow.text).toBeLessThan(wide.text - 100);
    expect(narrow.sum).toBeLessThanOrEqual(narrow.text);
    for (const by of [400, 4000, 400]) {
      await scroll(page, by);
      expect((await widths()).columns).toBe(narrow.columns);
    }
    await page.setViewportSize({ width: 1280, height: 720 });
    await expect.poll(async () => (await widths()).columns).toBe(wide.columns);
  });

  /** The view's position, the drawn rows standing in it, and where the text `line` stands. */
  const place = (page: Page, line: string) =>
    page.evaluate((line) => {
      const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
      const scroller = root.querySelector(".cm-scroller")!;
      const edge = scroller.getBoundingClientRect();
      const inView = (el: Element) => el.getBoundingClientRect().bottom > edge.top && el.getBoundingClientRect().top < edge.bottom;
      const rows = [...root.querySelectorAll("table.serat-table-widget tbody tr[aria-rowindex]")].filter(inView).map((tr) => Number(tr.getAttribute("aria-rowindex")));
      const spacers = [...root.querySelectorAll(".serat-table-spacer")].filter(inView).length;
      const at = [...root.querySelectorAll(".cm-line")].find((l) => l.textContent === line);
      return { top: scroller.scrollTop, rows, spacers, line: !!at && inView(at) };
    }, line);

  /** The view stays as `wanted` says once it has: a correction that came later would move it away. */
  async function settles(page: Page, line: string, wanted: (p: Awaited<ReturnType<typeof place>>) => boolean) {
    await expect.poll(async () => wanted(await place(page, line))).toBe(true);
    await page.waitForTimeout(500);
    expect(wanted(await place(page, line)), JSON.stringify(await place(page, line))).toBe(true);
  }

  const atTop = (p: { top: number; rows: number[]; spacers: number }) => p.top === 0 && p.rows[0] === 2 && p.spacers === 0;

  test("Ctrl+End then Ctrl+Home stands at the top, and so does an undo made from far down", async ({ page }) => {
    await show(page, 500);
    await page.locator(".cm-line", { hasText: "above" }).click();
    for (let i = 0; i < 2; i += 1) {
      await page.keyboard.press("Control+End");
      await settles(page, "after 39", (p) => p.line);
      await page.keyboard.press("Control+Home");
      await settles(page, "above", atTop);
    }
    await page.keyboard.type("new ");
    await scroll(page, 9000);
    await page.keyboard.press("Control+z");
    await settles(page, "above", atTop);
  });

  test("a caret moved to just below the table is shown with the rows above it, none left blank", async ({ page }) => {
    await show(page, 500);
    await page.locator(".cm-line", { hasText: "above" }).click();
    await page.evaluate(() => {
      const view = (document.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-content") as any).cmTile.root.view;
      view.dispatch({ selection: { anchor: view.state.doc.toString().indexOf("below") + 5 }, scrollIntoView: true });
    });
    const shown = (p: Awaited<ReturnType<typeof place>>) => p.line && p.rows.includes(501) && p.spacers === 0;
    await settles(page, "below", (p) => p.line && shown(p));
    await page.keyboard.type("x");
    await settles(page, "belowx", shown);
  });

  /** Puts `note` in the editor, and waits for the table's held columns. */
  async function put(page: Page, note: string) {
    await page.evaluate((note) => {
      const view = (document.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-content") as any).cmTile.root.view;
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: note }, selection: { anchor: 0 }, scrollIntoView: true });
    }, note);
    await expect(page.locator("table.serat-table-widget colgroup col").first()).toBeAttached();
  }

  test("a link to a heading right below the table arrives there, with the table's last rows above it", async ({ page }) => {
    const near = ["above", "", "| a | b | c |", "|---|---|---|", ...rows(500), "", "## Near", "", "text", "", ...Array.from({ length: 40 }, (_, i) => `after ${i}\n`)].join("\n");
    await page.evaluate((notes) => sessionStorage.setItem("notes", JSON.stringify(notes)), { "Home.md": "first\n\ngo [[Near#Near]] and [[Home]] now", "Near.md": near });
    await page.reload();
    await page.locator(".cm-line .serat-link-resolved", { hasText: "Near" }).click();
    await settles(page, "## Near", (p) => p.line && p.rows.includes(501) && p.spacers === 0);
  });

  test("a row with more cells than the header stays inside the table's border", async ({ page }) => {
    const ragged = rows(200);
    ragged[3] = "| r3 | short | [[Target]] | one cell too many |";
    await put(page, ["above", "", "| a | b | c |", "|---|---|---|", ...ragged].join("\n"));
    const table = page.locator("table.serat-table-widget");
    const extra = table.locator("td", { hasText: "one cell too many" });
    await expect(extra).toBeVisible();
    const [cell, whole] = [(await extra.boundingBox())!, (await table.boundingBox())!];
    expect(cell.width).toBeGreaterThan(20);
    expect(cell.x + cell.width).toBeLessThanOrEqual(whole.x + whole.width + 0.5);
  });

  for (const away of [false, true]) test(`a face that arrives after the columns were taken has them taken again${away ? ", the table out of the editor's viewport" : ""}`, async ({ page }) => {
    // The cells ask for a family that is not there yet, so the columns are taken in the fallback.
    await page.evaluate(() => {
      // A constructed sheet: the app's CSP refuses a `<style>` element.
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(".serat-table-widget :is(th, td) { font-family: Late, monospace !important; }");
      const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
      root.adoptedStyleSheets = [...root.adoptedStyleSheets, sheet];
    });
    await put(page, ["above", "", "| a | b | c |", "|---|---|---|", ...rows(200), "", ...Array.from({ length: 300 }, (_, i) => `after ${i}\n`)].join("\n"));
    const columns = () =>
      page.evaluate(() => {
        const cells = document.querySelector(".cm-editor-host")!.shadowRoot!.querySelectorAll("table.serat-table-widget thead th");
        return [...cells].map((th) => Math.round(th.getBoundingClientRect().width)).join(" ");
      });
    const before = await columns();
    if (away) {
      await scroll(page, 1e7);
      await expect(page.locator("table.serat-table-widget")).toHaveCount(0);
    }
    // A face of the bundle under that name: the editor's width stays, and only `loadingdone` tells of it.
    const face = fs.readdirSync(path.join(DIST, "assets")).find((name) => /^bricolage-grotesque.*woff2$/.test(name))!;
    await page.evaluate(async (url) => {
      const late = new FontFace("Late", `url(${url})`);
      document.fonts.add(late);
      await late.load();
    }, `/assets/${face}`);
    if (away) await scroll(page, -1e7);
    await expect.poll(columns).not.toBe(before);
  });

  for (const cause of ["a narrower window", "a face that arrives"]) {
    test(`the line just below the table stays at the view's top edge through ${cause}`, async ({ page }) => {
      await show(page, 500);
      await scroll(page, 1e7);
      // Where the line `below` stands, from the view's top edge.
      const below = () =>
        page.evaluate(() => {
          const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
          const line = [...root.querySelectorAll(".cm-line")].find((l) => l.textContent === "below");
          return line ? Math.round(line.getBoundingClientRect().top - root.querySelector(".cm-scroller")!.getBoundingClientRect().top) : null;
        });
      // Up until the line is drawn, then it is put at the edge.
      for (let i = 0; i < 20 && (await below()) === null; i += 1) await scroll(page, -300);
      await scroll(page, (await below())!);
      await page.waitForTimeout(300);
      expect(Math.abs((await below())!)).toBeLessThan(3);
      if (cause === "a narrower window") await page.setViewportSize({ width: 1000, height: 720 });
      else await page.evaluate(() => void document.fonts.dispatchEvent(new Event("loadingdone")));
      await page.waitForTimeout(700);
      const at = await below();
      expect(at, "the line is still drawn").not.toBeNull();
      expect(Math.abs(at!)).toBeLessThan(3);
    });
  }

  test("the row with the focus keeps it when the window's width changes", async ({ page }) => {
    const table = await show(page, 500);
    await scroll(page, 9000);
    const row = await page.evaluate(() => {
      const root = document.querySelector(".cm-editor-host")!.shadowRoot!;
      const edge = root.querySelector(".cm-scroller")!.getBoundingClientRect();
      const shown = [...root.querySelectorAll("table.serat-table-widget tbody tr[aria-rowindex]")].find(
        (tr) => tr.querySelector("a") && tr.getBoundingClientRect().top > edge.top + 100,
      )!;
      return shown.getAttribute("aria-rowindex")!;
    });
    const link = table.locator(`tr[aria-rowindex="${row}"] a`);
    await link.focus();
    // Out of view: only its being focused keeps the row drawn while the widths are taken again.
    await scroll(page, 5000);
    await expect(link).toBeFocused();
    const width = (await table.boundingBox())!.width;
    await page.setViewportSize({ width: 1000, height: 700 });
    await expect.poll(async () => (await table.boundingBox())!.width).toBeLessThan(width - 100);
    await page.waitForTimeout(300);
    await expect(link).toBeFocused();
  });

  test("the row with the focus stays drawn, and Tab goes on through the table", async ({ page }) => {
    const table = await show(page, 500);
    await table.locator('tr[aria-rowindex="4"] a').focus();
    await scroll(page, 5000);
    await expect(table.locator('tr[aria-rowindex="4"] a')).toBeFocused();
    for (let i = 5; i <= 60; i += 1) {
      await page.keyboard.press("Tab");
      await expect(table.locator(`tr[aria-rowindex="${i}"] a`)).toBeFocused();
    }
  });

  test("keys typed above the table leave its rows alone", async ({ page }) => {
    const table = await show(page, 500);
    await page.evaluate(() => {
      const t = document.querySelector(".cm-editor-host")!.shadowRoot!.querySelector("table.serat-table-widget")!;
      (window as any).__changes = 0;
      new MutationObserver((list) => ((window as any).__changes += list.length)).observe(t, { subtree: true, childList: true, attributes: true, characterData: true });
    });
    await page.locator(".cm-line", { hasText: "above" }).click();
    await page.keyboard.type("typed text");
    await page.waitForTimeout(200);
    await expect(page.locator(".cm-line", { hasText: "typed text" })).toBeVisible();
    expect(await page.evaluate(() => (window as any).__changes)).toBe(0);
    await expect(table.locator("tbody tr[aria-rowindex]").first()).toBeAttached();
  });
});

// Task #452 (FR-EDT-10, FR-EDT-03, FR-NAV-04): pictures in the split preview. jsdom loads and scrolls nothing.
test.describe("pictures in the split preview", () => {
  const SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="100" height="300"/>';

  async function openSplit(page: Page, notes: Record<string, string>): Promise<Locator> {
    // The asset scheme is the app's own: here it is answered late, by the test.
    await page.addInitScript(() => {
      const src = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, "src")!;
      Object.defineProperty(HTMLImageElement.prototype, "src", {
        ...src,
        set(value: string) {
          src.set!.call(this, value.replace("serat-asset://localhost/", "/asset/"));
        },
      });
    });
    await page.route(`${ORIGIN}/asset/**`, async (route) => {
      await new Promise((r) => setTimeout(r, 700));
      await route.fulfill({ contentType: "image/svg+xml", body: SVG });
    });
    await page.evaluate((files) => sessionStorage.setItem("split", JSON.stringify(files)), notes);
    await page.reload();
    const pane = page.locator(".serat-preview");
    await expect(pane.locator("a").first()).toBeVisible();
    return pane;
  }

  test("a heading stays in view when pictures above it arrive, without scroll anchoring", async ({ page }) => {
    const pane = await openSplit(page, {
      "Home.md": "# Home\n\nto [[Pictures#Risks]]\n",
      "Pictures.md": `# Pictures\n\n![[a.png]]\n\n![[b.png]]\n\n![[c.png]]\n\n## Risks\n\n${"text\n\n".repeat(40)}`,
    });
    await pane.evaluate((el) => ((el as HTMLElement).style.overflowAnchor = "none")); // WebKit has none
    await pane.locator("a", { hasText: "Pictures#Risks" }).click();
    await expect.poll(() => pane.locator("img").evaluateAll((all) => all.filter((i) => (i as HTMLImageElement).complete && i.clientHeight === 300).length)).toBe(3);
    await expect(pane.locator("h2", { hasText: "Risks" })).toBeInViewport();
    // Once the person has scrolled, nothing moves the pane back.
    await pane.hover();
    await page.mouse.wheel(0, -2000);
    await expect.poll(() => pane.evaluate((el) => el.scrollTop)).toBe(0);
    await pane.locator("img").first().evaluate((img) => img.dispatchEvent(new Event("load")));
    await page.waitForTimeout(100);
    expect(await pane.evaluate((el) => el.scrollTop)).toBe(0);
  });

  test("a picture the index did not know yet is drawn after the index changes, with no edit", async ({ page }) => {
    const pane = await openSplit(page, { "Home.md": "# Home\n\n[[Target]] ![[late.png]]\n" });
    await page.waitForTimeout(300);
    await expect(pane).toContainText("late.png");
    await expect(pane).not.toContainText("not loaded");
    await expect(pane.locator("img")).toHaveCount(0);
    await page.evaluate(() => {
      (window as any).__indexed = true;
      (window as any).__emit("index://changed", { vault_id: "v1", seq: 1 });
    });
    await expect(pane.locator("img")).toHaveAttribute("src", "/asset/pics/late.png");
  });

  // A later opening with nothing changed announces only that the index is ready: no `index://changed` follows.
  for (const view of ["split preview", "live view"] as const) {
    test(`the index becoming ready draws a picture it did not know, in the ${view}`, async ({ page }) => {
      const files = { "Home.md": "# Home\n\n[[Target]] ![[late.png]]\n\nlast\n" };
      let pane = page.locator(".cm-content");
      if (view === "split preview") pane = await openSplit(page, files);
      else {
        await page.route(`${ORIGIN}/asset/**`, (route) => route.fulfill({ contentType: "image/svg+xml", body: SVG }));
        await page.addInitScript(() => {
          const src = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, "src")!;
          Object.defineProperty(HTMLImageElement.prototype, "src", {
            ...src,
            set(value: string) {
              src.set!.call(this, value.replace("serat-asset://localhost/", "/asset/"));
            },
          });
        });
        await page.evaluate((notes) => sessionStorage.setItem("notes", JSON.stringify(notes)), files);
        await page.reload();
      }
      await expect(pane).toContainText("late.png");
      await expect(pane).not.toContainText("not loaded");
      await expect(pane.locator("img:not(.cm-widgetBuffer)")).toHaveCount(0);
      // Past the start's own redraws, which would ask again by themselves and hide a missing refresh.
      await page.waitForTimeout(1500);
      await page.evaluate(() => {
        (window as any).__indexed = true;
        (window as any).__emit("index://status", { vault_id: "v1", state: { kind: "ready", note_count: 2 } });
      });
      await expect(pane.locator("img:not(.cm-widgetBuffer)")).toHaveAttribute("src", "/asset/pics/late.png");
    });
  }
});

// Task #459 (FR-EDT-02, FR-EDT-10, NFR-SEC-01, NFR-SEC-06): pictures written `![alt](address)`. Where none is drawn
// there is a mark, no `<img>`, and the browser asks for nothing; jsdom requests nothing either way.
const LIST = JSON.parse(fs.readFileSync(path.join(APP, "../../bench/compat/corpus/markdown-images.json"), "utf8")) as {
  cases: Array<{ written: string; address: string; mark: "web" | "other" | "not-loaded" | null }>;
};
const REFUSED = LIST.cases.filter((c) => c.mark !== null);
const MARKS = { web: "[web image, never downloaded: ", other: "[image not shown, not a file of this vault: ", "not-loaded": "[image not loaded" };

test.describe("pictures written with an address", () => {
  // The live view draws the lines in view only: every case of the list is to be in it.
  test.use({ viewport: { width: 1280, height: 2400 } });
  const SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"/>';
  const note = (first: string) => [first, "", ...REFUSED.map((c, i) => `n${i} ![a${i}](${c.written}) end\n`), "![ok](ok.png)", "", "last", ""].join("\n");

  /** Every address the page asks for, but those of the app itself. */
  async function openPictures(page: Page, setting: "split" | "notes", text: string): Promise<string[]> {
    const requested: string[] = [];
    await page.addInitScript(() => {
      const src = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, "src")!;
      Object.defineProperty(HTMLImageElement.prototype, "src", {
        ...src,
        set(value: string) {
          src.set!.call(this, value.replace("serat-asset://localhost/", "/asset/"));
        },
      });
    });
    await page.route(`${ORIGIN}/asset/**`, (route) => route.fulfill({ contentType: "image/svg+xml", body: SVG }));
    await page.evaluate(([key, files]) => sessionStorage.setItem(key, files), [setting, JSON.stringify({ "Home.md": text })]);
    page.on("request", (request) => {
      const url = request.url();
      const own = url.startsWith(`${ORIGIN}/`) && /\.(html|js|css|woff2?)$|\/mock\.js$/.test(new URL(url).pathname);
      if (!own) requested.push(url);
    });
    await page.reload();
    return requested;
  }

  const shown = (pane: Locator) => pane.locator(".serat-embed-placeholder").allTextContents();

  for (const view of ["live", "split"] as const) {
    test(`each refused one has its mark, no <img> and no request, in the ${view} view`, async ({ page }) => {
      const requested = await openPictures(page, view === "split" ? "split" : "notes", note("# Home [[Target]]"));
      const pane = page.locator(view === "split" ? ".serat-preview" : ".cm-content");
      await expect(pane.locator(".serat-embed-placeholder")).toHaveCount(REFUSED.length);
      const marks = await shown(pane);
      REFUSED.forEach((c, i) => expect(marks[i], c.written).toBe(`${MARKS[c.mark!]}${c.mark === "not-loaded" ? ": " : ""}a${i}]`));
      await expect(pane.locator("img:not(.cm-widgetBuffer)")).toHaveCount(1);
      // Typed in too: nothing is asked for but the one picture.
      if (view === "live") {
        await page.locator(".cm-line", { hasText: "last" }).click();
        await page.keyboard.type(" and more");
        await page.waitForTimeout(600);
      }
      expect(requested).toEqual([`${ORIGIN}/asset/pics/ok.png`]);
      // What is outside the vault is not even sent to be looked up.
      const sent = await page.evaluate(() => (window as any).__addresses as string[]);
      expect(sent.filter((a) => /^(\/\/|[a-z][a-z0-9+.-]*:)/i.test(a) || a === "")).toEqual([]);
    });
  }

  test("a click on a picture or a mark puts the caret there; a picture in a link follows the link", async ({ page }) => {
    await openPictures(page, "notes", "# Home [[Target]]\n\n![a](ok.png)\n\nmid ![gone](no.png) end\n\n[![w](ok.png)](https://web.example/x) end\n\nlast\n");
    const content = page.locator(".cm-content");
    await expect(content.locator("img:not(.cm-widgetBuffer)")).toHaveCount(2);
    await content.locator("img:not(.cm-widgetBuffer)").first().click();
    await expect.poll(async () => (await state(page)).line).toBe("![a](ok.png)");
    await expect(content).toContainText("![a](ok.png)");
    await content.locator(".serat-embed-placeholder").click();
    await expect.poll(async () => (await state(page)).line).toBe("mid ![gone](no.png) end");
    await content.locator("img:not(.cm-widgetBuffer)").last().click();
    await expect.poll(() => page.evaluate(() => (window as any).__opened as string[])).toEqual(["https://web.example/x"]);
    expect((await state(page)).line).toBe("mid ![gone](no.png) end");
  });
});
