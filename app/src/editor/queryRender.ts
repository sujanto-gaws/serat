// Draws a query's answer or refusal into a plain DOM subtree (task #288; FR-VIW-01 read path, FR-STR-07,
// NFR-PRF-05, US-11/US-12). Display only: every value becomes a text node, never markup.

import { describeIndexState } from "@/stores/vault";
import { parseLinkInner } from "@/editor/linkState";
import type { QueryState } from "@/editor/queryRunner";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import type { QueryColumnKind } from "@/ipc/generated/QueryColumnKind";
import type { QueryRow } from "@/ipc/generated/QueryRow";
import type { QueryValue } from "@/ipc/generated/QueryValue";
import type { QueryWarning } from "@/ipc/generated/QueryWarning";

export interface QueryActions {
  openPath(path: string): void;
  /** A wikilink value, resolved against `fromPath`, the note that holds the query. */
  openLink(target: string, fromPath: string | null): void;
}

export interface RenderContext {
  actions: QueryActions;
  /** The note that holds the query. */
  fromPath: string | null;
  /** The calendar month shown, `YYYY-MM`; kept on the block so a re-run does not move it. */
  month: { value: string | null };
}

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
/** Columns that name the row, in order of preference, for the link to the row's note. */
const NAMING_COLUMNS = ["title", "text", "file.name", "file.path"];
const WIKILINK = /^!?\[\[([^[\]\n]+)\]\]$/;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

const count = (n: number): string => n.toLocaleString("en-US");
const rowsText = (n: number): string => `${count(n)} ${n === 1 ? "row" : "rows"}`;

function link(label: string, open: () => void): HTMLAnchorElement {
  const a = el("a", "serat-query-link", label);
  a.href = "#";
  a.addEventListener("mousedown", (event) => event.preventDefault());
  a.addEventListener("click", (event) => {
    event.preventDefault();
    open();
  });
  return a;
}

function appendValue(parent: HTMLElement, value: QueryValue, kind: QueryColumnKind, ctx: RenderContext): void {
  if (value === null) return; // missing is blank, never false or zero (grammar/lowering.md section 4)
  if (Array.isArray(value)) {
    value.forEach((item, index) => {
      if (index > 0) parent.append(", ");
      appendValue(parent, item, "any", ctx);
    });
    return;
  }
  const text = String(value);
  const wiki = typeof value === "string" ? WIKILINK.exec(value) : null;
  if (wiki) {
    const parsed = parseLinkInner(wiki[1]);
    parent.append(link(parsed.display ?? parsed.target, () => ctx.actions.openLink(parsed.target, ctx.fromPath)));
  } else if (kind === "date") {
    const time = el("time", "", text);
    time.dateTime = text;
    parent.append(time);
  } else {
    parent.append(text);
  }
}

/** The cell that carries the link to the row's note. */
function namingColumn(answer: QueryAnswer): number {
  for (const name of NAMING_COLUMNS) {
    const at = answer.columns.findIndex((column) => column.name === name);
    if (at >= 0) return at;
  }
  return 0;
}

function appendCell(parent: HTMLElement, answer: QueryAnswer, row: QueryRow, index: number, ctx: RenderContext): void {
  const cell = row.cells[index];
  const value = cell ? cell.value : null;
  const source = row.source;
  const isWiki = typeof value === "string" && WIKILINK.test(value);
  if (source && index === namingColumn(answer) && !isWiki) {
    const label = value === null ? (source.path.split("/").pop() ?? source.path) : Array.isArray(value) ? value.join(", ") : String(value);
    parent.append(link(label, () => ctx.actions.openPath(source.path)));
    return;
  }
  appendValue(parent, value, answer.columns[index].kind, ctx);
}

/** The naming cell, then every other non-blank cell labelled with its column (list items and cards). */
function summary(answer: QueryAnswer, row: QueryRow, ctx: RenderContext): DocumentFragment {
  const out = document.createDocumentFragment();
  const first = namingColumn(answer);
  if (answer.columns.length > 0) {
    const head = el("span", "serat-query-item-name");
    appendCell(head, answer, row, first, ctx);
    out.append(head);
  } else if (row.source) {
    const path = row.source.path;
    out.append(link(path, () => ctx.actions.openPath(path)));
  }
  answer.columns.forEach((column, index) => {
    if (index === first || (row.cells[index]?.value ?? null) === null) return;
    const field = el("span", "serat-query-field");
    field.append(el("span", "serat-query-field-name", `${column.name}: `));
    appendCell(field, answer, row, index, ctx);
    out.append(" ", field);
  });
  return out;
}

/** Rows under their group key, in order of first appearance. */
function groups(rows: QueryRow[]): Array<{ label: string; rows: QueryRow[] }> {
  const found = new Map<string, { label: string; rows: QueryRow[] }>();
  for (const row of rows) {
    const key = JSON.stringify(row.group);
    let group = found.get(key);
    if (!group) {
      const value = row.group;
      const label = value === null ? "No value" : Array.isArray(value) ? value.join(", ") : String(value);
      const wiki = WIKILINK.exec(label);
      found.set(key, (group = { label: wiki ? (parseLinkInner(wiki[1]).display ?? wiki[1]) : label, rows: [] }));
    }
    group.rows.push(row);
  }
  return [...found.values()];
}

function table(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const wrap = el("div", "serat-query-scroll");
  const out = el("table", "serat-query-table");
  const numeric = (index: number) => (answer.columns[index].kind === "num" ? "serat-query-num" : "");
  const head = out.createTHead().insertRow();
  answer.columns.forEach((column, index) => {
    const th = el("th", numeric(index), column.name);
    th.scope = "col";
    head.append(th);
  });
  const sections = answer.view.grouped ? groups(answer.rows) : [{ label: null, rows: answer.rows }];
  for (const section of sections) {
    const body = el("tbody");
    if (section.label !== null) {
      const th = el("th", "serat-query-group", `${section.label} (${count(section.rows.length)})`);
      th.scope = "rowgroup";
      th.colSpan = Math.max(answer.columns.length, 1);
      body.insertRow().append(th);
    }
    for (const row of section.rows) {
      const tr = body.insertRow();
      answer.columns.forEach((_, index) => {
        const td = el("td", typeof row.cells[index]?.value === "number" ? "serat-query-num" : numeric(index));
        appendCell(td, answer, row, index, ctx);
        tr.append(td);
      });
    }
    out.append(body);
  }
  wrap.append(out);
  return wrap;
}

function items(answer: QueryAnswer, rows: QueryRow[], ctx: RenderContext): HTMLUListElement {
  const ul = el("ul", "serat-query-list");
  for (const row of rows) {
    const li = el("li");
    li.append(summary(answer, row, ctx));
    ul.append(li);
  }
  return ul;
}

function list(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  if (!answer.view.grouped) return items(answer, answer.rows, ctx);
  const out = el("div");
  for (const group of groups(answer.rows)) {
    out.append(el("div", "serat-query-group", `${group.label} (${count(group.rows.length)})`), items(answer, group.rows, ctx));
  }
  return out;
}

function board(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const out = el("div", "serat-query-board serat-query-scroll");
  for (const group of groups(answer.rows)) {
    const column = el("section", "serat-query-column");
    column.setAttribute("aria-label", group.label);
    column.append(el("div", "serat-query-group", `${group.label} (${count(group.rows.length)})`), items(answer, group.rows, ctx));
    out.append(column);
  }
  return out;
}

function isoDay(value: QueryValue): string | null {
  return typeof value === "string" && /^\d{4}-(0[1-9]|1[0-2])-\d{2}$/.test(value) ? value : null;
}

/** A month grid, Monday first. Shows one month with rows at a time; the first shown is the current month
 * or the next one that has rows, else the last. */
function calendar(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const out = el("div", "serat-query-calendar");
  const byDay = new Map<string, QueryRow[]>();
  const undated: QueryRow[] = [];
  for (const row of answer.rows) {
    const day = isoDay(row.date);
    if (day === null) undated.push(row);
    else byDay.set(day, [...(byDay.get(day) ?? []), row]);
  }
  const months = [...new Set([...byDay.keys()].map((day) => day.slice(0, 7)))].sort();
  const grid = el("div");
  const draw = (): void => {
    const month = ctx.month.value;
    if (month === null) return;
    const [year, m] = month.split("-").map(Number);
    const tbl = el("table", "serat-query-month");
    tbl.createCaption().textContent = `${MONTHS[m - 1]} ${year}`;
    const head = tbl.createTHead().insertRow();
    for (const name of WEEKDAYS) {
      const th = el("th", "", name);
      th.scope = "col";
      head.append(th);
    }
    const body = tbl.createTBody();
    const lead = (new Date(Date.UTC(year, m - 1, 1)).getUTCDay() + 6) % 7;
    const days = new Date(Date.UTC(year, m, 0)).getUTCDate();
    let tr = body.insertRow();
    for (let i = 0; i < lead; i++) tr.insertCell();
    for (let day = 1; day <= days; day++) {
      if ((lead + day - 1) % 7 === 0 && day > 1) tr = body.insertRow();
      const td = tr.insertCell();
      td.append(el("div", "serat-query-day", String(day)));
      const rows = byDay.get(`${month}-${String(day).padStart(2, "0")}`);
      if (rows) td.append(items(answer, rows, ctx));
    }
    while (tr.cells.length < 7) tr.insertCell();
    grid.replaceChildren(tbl);
  };
  if (months.length > 0) {
    if (ctx.month.value === null || !months.includes(ctx.month.value)) {
      const now = new Date();
      const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}`;
      ctx.month.value = months.find((month) => month >= today) ?? months[months.length - 1];
    }
    if (months.length > 1) {
      const nav = el("div", "serat-query-nav");
      const buttons = ([
        ["Previous month", -1],
        ["Next month", 1],
      ] as const).map(([label, step]) => {
        const button = el("button", "", label);
        button.type = "button";
        button.addEventListener("mousedown", (event) => event.preventDefault());
        button.addEventListener("click", () => {
          const next = months[months.indexOf(ctx.month.value ?? "") + step];
          if (next === undefined) return;
          ctx.month.value = next;
          draw();
          enable();
        });
        nav.append(button);
        return button;
      });
      const enable = (): void => {
        const at = months.indexOf(ctx.month.value ?? "");
        // aria-disabled, not disabled: a disabled button would drop the keyboard focus it holds.
        buttons[0].setAttribute("aria-disabled", String(at <= 0));
        buttons[1].setAttribute("aria-disabled", String(at >= months.length - 1));
      };
      enable();
      out.append(nav);
    }
    draw();
    out.append(grid);
  }
  if (undated.length > 0) {
    out.append(el("div", "serat-query-note", `${rowsText(undated.length)} without a date`), items(answer, undated, ctx));
  }
  return out;
}

function view(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  if (answer.rows.length === 0) return el("div", "serat-query-note", "No results");
  switch (answer.view.kind) {
    case "list":
      return list(answer, ctx);
    case "board":
      return board(answer, ctx);
    case "calendar":
      return calendar(answer, ctx);
    case "gallery": {
      const out = el("div");
      out.append(el("div", "serat-query-note", "Gallery view is not available yet. Shown as a table."), table(answer, ctx));
      return out;
    }
    default:
      return table(answer, ctx);
  }
}

function warningText(warning: QueryWarning): string {
  switch (warning.code) {
    case "expensive":
      return `Expensive query: about ${count(warning.estimate)} index lookups.`;
    case "unresolved-link":
      return `No note or file found for ${warning.targets.join(", ")}. A link that resolves to nothing matches no rows.`;
    default:
      return warning.diagnostic.message;
  }
}

/** The text of a refusal, one line per problem. */
function refusal(state: QueryState): string[] {
  const error = state.error;
  if (error === null) return [];
  if (error === "failed") return ["The query could not be run."];
  switch (error.kind) {
    case "sq_compile":
      return error.diagnostics.map((diagnostic) => diagnostic.message);
    case "types_updating":
      return [
        state.answer
          ? "Types are updating. These rows are from before the change."
          : "Types are updating. The query runs again when the index changes.",
      ];
    case "expensive":
      return [`Query not run: it is too expensive, about ${count(error.estimate)} index lookups. Narrow the from clause, for example to a type, tag or folder.`];
    case "index_unavailable":
      return [`Results are not available yet. ${describeIndexState(error.state)}`];
    default:
      return ["The query could not be run."];
  }
}

/** The block's body and the one line a screen reader hears when it changes. */
export function renderQueryState(state: QueryState, ctx: RenderContext): { body: Node[]; announcement: string } {
  const body: Node[] = [];
  const problems = refusal(state);
  for (const problem of problems) body.push(el("div", "serat-query-refusal", problem));
  const answer = state.answer;
  if (answer) {
    body.push(view(answer, ctx));
    if (answer.truncated) body.push(el("div", "serat-query-note", `Showing the first ${rowsText(answer.rows.length)}.`));
    for (const warning of answer.warnings) body.push(el("div", "serat-query-warning", warningText(warning)));
  }
  const said = problems.length > 0 ? [...problems] : [`Query result: ${answer?.truncated ? "first " : ""}${rowsText(answer?.rows.length ?? 0)}.`];
  // The warnings that change what the rows mean are heard too (NFR-PRF-05); compiler notes stay visual.
  for (const warning of answer?.warnings ?? []) {
    if (warning.code !== "compiler") said.push(warningText(warning));
  }
  const announcement = said.join(" ");
  return { body, announcement };
}
