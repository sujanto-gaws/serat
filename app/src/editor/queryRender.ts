// Draws a query's answer or refusal into a plain DOM subtree (task #288; FR-VIW-01 read path, FR-STR-07,
// NFR-PRF-05, US-11/US-12; docs/03-design/ui/query-block.md and index-state-copy.md, "Query blocks").
// Display only: every value becomes a text node, never markup.

import { describeIndexState, describeRebuildReason } from "@/stores/vault";
import { parseLinkInner } from "@/editor/linkState";
import type { QueryState } from "@/editor/queryRunner";
import type { IndexState } from "@/ipc/generated/IndexState";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import type { QueryCell } from "@/ipc/generated/QueryCell";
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
/** What `coerce.rs` accepts as a number: an undeclared field arrives as a string. */
const NUMERIC = /^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$/;
/** A literal that did not coerce, by the column's kind. */
const UNCOERCED: Partial<Record<QueryColumnKind, string>> = { num: "not a number", date: "not a date", bool: "not true or false" };

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

const count = (n: number): string => n.toLocaleString("en-US");
const rowsText = (n: number): string => `${count(n)} ${n === 1 ? "row" : "rows"}`;
const rounded = new Intl.NumberFormat("en-US", { maximumSignificantDigits: 2 });
const lookups = (n: number): string => `about ${rounded.format(n)} index ${n === 1 ? "lookup" : "lookups"}`;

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
  if (typeof value === "boolean") {
    const glyph = el("span", "", value ? "\u2713" : "\u2717");
    glyph.setAttribute("aria-hidden", "true");
    parent.append(glyph, el("span", "serat-query-hidden", String(value)));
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

/** The column that names the row and links to its note, or -1. */
function namingColumn(answer: QueryAnswer): number {
  for (const name of NAMING_COLUMNS) {
    const at = answer.columns.findIndex((column) => column.name === name);
    if (at >= 0) return at;
  }
  return -1;
}

/** Whether the row needs a link of its own: no naming column, or that cell is itself a wikilink. */
function needsNoteLink(answer: QueryAnswer, row: QueryRow): boolean {
  if (!row.source) return false;
  const at = namingColumn(answer);
  const value = row.cells[at]?.value;
  return at < 0 || (typeof value === "string" && WIKILINK.test(value));
}

const fileName = (path: string): string => path.split("/").pop() ?? path;

function noteLink(path: string, ctx: RenderContext): HTMLAnchorElement {
  return link(fileName(path), () => ctx.actions.openPath(path));
}

/** The literal that did not coerce, when that is why the cell has no value. */
function uncoerced(cell: QueryCell | undefined, kind: QueryColumnKind): { raw: string; why: string } | null {
  const why = UNCOERCED[kind];
  const raw = cell?.anchor?.raw ?? null;
  return cell?.value === null && raw !== null && why ? { raw, why } : null;
}

function appendCell(parent: HTMLElement, answer: QueryAnswer, row: QueryRow, index: number, ctx: RenderContext): void {
  const cell = row.cells[index];
  const value = cell ? cell.value : null;
  const source = row.source;
  const kind = answer.columns[index].kind;
  if (source && index === namingColumn(answer) && !needsNoteLink(answer, row)) {
    const label = value === null ? fileName(source.path) : Array.isArray(value) ? value.join(", ") : String(value);
    parent.append(link(label, () => ctx.actions.openPath(source.path)));
    return;
  }
  const bad = uncoerced(cell, kind);
  if (bad) {
    const span = el("span", "serat-query-uncoerced", bad.raw);
    span.title = bad.why;
    span.append(el("span", "serat-query-hidden", ` (${bad.why})`));
    parent.append(span);
    return;
  }
  appendValue(parent, value, kind, ctx);
}

/** The naming value (or the note's own link), then every other non-blank cell labelled with its column
 * (list items and cards). */
function summary(answer: QueryAnswer, row: QueryRow, ctx: RenderContext): DocumentFragment {
  const out = document.createDocumentFragment();
  const own = needsNoteLink(answer, row);
  const first = own ? -1 : namingColumn(answer);
  if (own && row.source) out.append(noteLink(row.source.path, ctx));
  if (first >= 0) {
    const head = el("span", "serat-query-item-name");
    appendCell(head, answer, row, first, ctx);
    out.append(head);
  }
  answer.columns.forEach((column, index) => {
    const cell = row.cells[index];
    if (index === first || ((cell?.value ?? null) === null && !uncoerced(cell, column.kind))) return;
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

function isNumber(value: QueryValue, kind: QueryColumnKind): boolean {
  if (typeof value === "number") return true;
  return kind === "any" && typeof value === "string" && NUMERIC.test(value) && Number.isFinite(Number(value));
}

function table(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const wrap = el("div", "serat-query-scroll");
  const out = el("table", "serat-query-table");
  const numeric = (index: number) => (answer.columns[index].kind === "num" ? "serat-query-num" : "");
  const noteColumn = answer.rows.some((row) => needsNoteLink(answer, row));
  const head = out.createTHead().insertRow();
  if (noteColumn) {
    const th = el("th");
    th.scope = "col";
    th.append(el("span", "serat-query-hidden", "Note"));
    head.append(th);
  }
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
      th.colSpan = Math.max(answer.columns.length + (noteColumn ? 1 : 0), 1);
      body.insertRow().append(th);
    }
    for (const row of section.rows) {
      const tr = body.insertRow();
      if (noteColumn) {
        const td = tr.insertCell();
        if (row.source && needsNoteLink(answer, row)) td.append(noteLink(row.source.path, ctx));
      }
      answer.columns.forEach((column, index) => {
        const td = el("td", isNumber(row.cells[index]?.value ?? null, column.kind) ? "serat-query-num" : numeric(index));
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
  // A date with a time lands on its day.
  return typeof value === "string" && /^\d{4}-(0[1-9]|1[0-2])-\d{2}($|T)/.test(value) ? value.slice(0, 10) : null;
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
  const now = new Date();
  const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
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
      const date = `${month}-${String(day).padStart(2, "0")}`;
      if (date === today) {
        td.className = "serat-query-today";
        td.setAttribute("aria-current", "date");
      }
      const rows = byDay.get(date);
      if (rows) td.append(items(answer, rows, ctx));
    }
    while (tr.cells.length < 7) tr.insertCell();
    grid.replaceChildren(tbl);
  };
  if (months.length > 0) {
    if (ctx.month.value === null || !months.includes(ctx.month.value)) {
      ctx.month.value = months.find((month) => month >= today.slice(0, 7)) ?? months[months.length - 1];
    }
    if (months.length > 1) {
      const nav = el("div", "serat-query-nav");
      const buttons = ([
        ["Earlier", -1],
        ["Later", 1],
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
  if (answer.rows.length === 0) return el("div", "serat-query-note", "No rows match this query.");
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
      return `This query is costly: ${lookups(warning.estimate)}. It still ran. Narrowing from to a type or folder makes it cheaper.`;
    case "unresolved-link": {
      const { targets } = warning;
      const shown = targets.slice(0, 3).map((target) => `[[${target}]]`);
      const more = targets.length > 3 ? ` +${targets.length - 3}` : "";
      return `No note or file found for ${shown.join(", ")}${more}, so ${targets.length === 1 ? "it" : "they"} matched nothing.`;
    }
    default:
      return warning.diagnostic.message;
  }
}

function unavailableText(state: IndexState): string {
  switch (state.kind) {
    case "opening":
      return `Results are not ready yet. ${describeIndexState(state)}`;
    case "rebuilding":
      return `${describeRebuildReason(state.reason)}. Results appear when it finishes.`;
    case "unavailable":
      return `Results are unavailable: ${state.message}`;
    default:
      return "The index could not be read. The query runs again when the index changes.";
  }
}

/** The text of a refusal, one line per problem. */
function refusal(state: QueryState): string[] {
  const error = state.error;
  if (error === null) return [];
  if (error === "failed") return ["The query could not be run."];
  switch (error.kind) {
    case "sq_compile": {
      const n = error.diagnostics.length;
      const heading = n === 1 ? "This query has an error, so nothing ran." : `This query has ${count(n)} errors, so nothing ran.`;
      return [heading, ...error.diagnostics.map((diagnostic) => diagnostic.message)];
    }
    case "types_updating":
      return [
        state.answer
          ? "Types are updating. These rows are from before the change."
          : "Types are updating. The query runs again when the index changes.",
      ];
    case "expensive":
      return [`Not run: this query would take ${lookups(error.estimate)}, which is too many. Narrow from to a type or folder, or stop sorting and filtering by a rollup.`];
    case "index_unavailable":
      return [unavailableText(error.state)];
    default:
      return ["The query could not be run."];
  }
}

/** A line of the block. In the block's own wording the SQ keyword `from` is set as code. */
function line(className: string, text: string, ownWording: boolean): HTMLDivElement {
  const out = el("div", className);
  if (!ownWording) {
    out.textContent = text;
    return out;
  }
  text.split(/\b([Nn]arrow(?:ing)?) from\b/).forEach((part, index) => {
    if (index % 2 === 0) out.append(part);
    else out.append(`${part} `, el("code", "serat-query-code", "from"));
  });
  return out;
}

/** The block's body and the one line a screen reader hears when it changes. */
export function renderQueryState(state: QueryState, ctx: RenderContext): { body: Node[]; announcement: string } {
  const body: Node[] = [];
  const error = state.error;
  const problems = refusal(state);
  const costly = error !== null && error !== "failed" && error.kind === "expensive";
  for (const problem of problems) body.push(line("serat-query-refusal", problem, costly));
  const answer = state.answer;
  if (answer) {
    for (const warning of answer.warnings) body.push(line("serat-query-warning", warningText(warning), warning.code === "expensive"));
    body.push(view(answer, ctx));
    if (answer.truncated) {
      const n = answer.rows.length;
      body.push(el("div", "serat-query-note", `Showing the first ${count(n)} of at least ${rowsText(n + 1)}. Narrow the query or add limit to choose which.`));
    }
  }
  const said =
    problems.length === 0
      ? [`Query result: ${answer?.truncated ? "first " : ""}${rowsText(answer?.rows.length ?? 0)}.`]
      : error !== null && error !== "failed" && error.kind === "sq_compile"
        ? problems.slice(0, 2)
        : [...problems];
  said.push(...(answer?.warnings ?? []).map(warningText));
  return { body, announcement: said.join(" ") };
}
