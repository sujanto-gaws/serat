// Draws a query's answer or refusal into a plain DOM subtree (task #288; FR-VIW-01 read path, FR-STR-07,
// NFR-PRF-05, US-11/US-12; docs/03-design/ui/query-block.md and index-state-copy.md, "Query blocks").
// Display only: every value becomes a text node, never markup.

import { describeIndexState, describeRebuildReason } from "@/stores/vault";
import type { DrawStep } from "@/editor/queryDraw";
import { parseLinkInner } from "@/editor/linkState";
import type { BlockMemory, QueryState } from "@/editor/queryRunner";
import { numericValue, sortRows } from "@/editor/querySort";
import { RowWindow, type Section, WINDOW_AFTER_LINES } from "@/editor/queryWindow";
import type { IndexState } from "@/ipc/generated/IndexState";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import type { QueryCell } from "@/ipc/generated/QueryCell";
import type { QueryColumnKind } from "@/ipc/generated/QueryColumnKind";
import type { QueryRow } from "@/ipc/generated/QueryRow";
import type { QueryValue } from "@/ipc/generated/QueryValue";
import type { QueryWarning } from "@/ipc/generated/QueryWarning";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";
import type { QueryDiagnostic } from "@/ipc/generated/QueryDiagnostic";

export interface QueryActions {
  openPath(path: string): void;
  /** A wikilink value, resolved against `fromPath`, the note that holds the query. */
  openLink(target: string, fromPath: string | null): void;
  /** How link values resolve, for unresolved styling and gallery covers. Absent: neither. */
  resolveLinks?(fromPath: string, targets: string[]): Promise<LinkResolution[]>;
}

export interface RenderContext {
  actions: QueryActions;
  /** The note that holds the query. */
  fromPath: string | null;
  /** The block's source, which compile errors quote. */
  text: string;
  /** What the reader chose in this block (month, sort, opened days). Held in memory, never written. */
  memory: BlockMemory;
  /** Draws the block again after the reader changed `memory`. */
  redraw(): void;
  /** Says that a header sorted the rows, or with null that none does any more. */
  sorted?(message: string | null): void;
  /** Puts the caret at `offset` of the block's source. */
  editQuery?(offset: number): void;
  /** Present: rows are not appended but queued here, in document order, for a chunked draw (queryDraw.ts). */
  later?: DrawStep[];
}

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
/** Columns that name the row, in order of preference, for the link to the row's note. */
const NAMING_COLUMNS = ["title", "text", "file.name", "file.path"];
export const WIKILINK = /^!?\[\[([^[\]\n]+)\]\]$/;
/** Rows a calendar day shows before `+N more`. */
const DAY_ROWS = 3;
/** A literal that did not coerce, by the column's kind. */
const UNCOERCED: Partial<Record<QueryColumnKind, string>> = { num: "not a number", date: "not a date", bool: "not true or false" };

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

/** Appends a row, now or in its turn of a chunked draw. */
function addRow(ctx: RenderContext, parent: Node, build: () => Node): void {
  if (ctx.later) ctx.later.push(() => parent.appendChild(build()));
  else parent.appendChild(build());
}

/** A view whose rows do not stack one to a line says what height to hold for a chunked draw. */
function holds(view: HTMLElement, lines: number): void {
  view.dataset.reserve = `calc(var(--serat-type-ui-line) * ${lines})`;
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
    const a = link(parsed.display ?? parsed.target, () => ctx.actions.openLink(parsed.target, ctx.fromPath));
    a.dataset.target = parsed.target;
    parent.append(a);
  } else if (kind === "date") {
    const time = el("time", "", text);
    time.dateTime = text;
    parent.append(time);
  } else {
    parent.append(text);
  }
}

/** Every wikilink target an answer holds, drawn or not. */
export function linkTargets(answer: QueryAnswer): string[] {
  return answer.rows.flatMap(coverCandidates);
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
      found.set(key, (group = { label: wiki ? (parseLinkInner(wiki[1]).display ?? parseLinkInner(wiki[1]).target) : label, rows: [] }));
    }
    group.rows.push(row);
  }
  return [...found.values()];
}

/** A button of the block that keeps the editor's focus when clicked. */
function button(className: string, label: string, press: () => void): HTMLButtonElement {
  const out = el("button", className, label);
  out.type = "button";
  out.addEventListener("mousedown", (event) => event.preventDefault());
  out.addEventListener("click", press);
  return out;
}

/** The header of a column, a sort button unless the column holds lists. The sort cycles ascending,
 * descending, then the query's own order. */
function header(answer: QueryAnswer, index: number, className: string, ctx: RenderContext): HTMLTableCellElement {
  const { name, kind } = answer.columns[index];
  const th = el("th", className);
  th.scope = "col";
  if (kind === "list") {
    th.textContent = name;
    return th;
  }
  const direction = ctx.memory.sort?.column === index ? ctx.memory.sort.direction : null;
  if (direction) th.setAttribute("aria-sort", direction);
  const sort = button("serat-query-sort", name, () => {
    const next = direction === null ? "ascending" : direction === "ascending" ? "descending" : null;
    ctx.memory.sort = next ? { column: index, direction: next } : null;
    ctx.redraw();
    ctx.sorted?.(next && `Sorted by ${name}, ${next}.`); // null: back to what the block said before
  });
  const chevron = el("span", "serat-query-chevron");
  chevron.setAttribute("aria-hidden", "true");
  sort.append(chevron);
  th.append(sort);
  return th;
}

/** Whether a header sorts the table shown. */
function isSorted(answer: QueryAnswer, ctx: RenderContext): boolean {
  const column = ctx.memory.sort ? answer.columns[ctx.memory.sort.column] : undefined;
  return !!column && column.kind !== "list" && answer.view.kind === "table";
}

function table(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const wrap = el("div", "serat-query-scroll");
  wrap.dataset.roving = "table";
  const out = el("table", "serat-query-table");
  out.setAttribute("role", "grid");
  const numeric = (index: number) => (answer.columns[index].kind === "num" ? "serat-query-num" : "");
  const noteColumn = answer.rows.some((row) => needsNoteLink(answer, row));
  const head = out.createTHead().insertRow();
  if (noteColumn) {
    const th = el("th");
    th.scope = "col";
    th.append(el("span", "serat-query-hidden", "Note"));
    head.append(th);
  }
  answer.columns.forEach((_, index) => head.append(header(answer, index, numeric(index), ctx)));
  const sections = answer.view.grouped ? groups(answer.rows) : [{ label: null, rows: answer.rows }];
  const columns = Math.max(answer.columns.length + (noteColumn ? 1 : 0), 1);
  let windowed = false;
  const tableRow = (row: QueryRow): HTMLTableRowElement => {
    const tr = el("tr");
    if (noteColumn) {
      const td = tr.insertCell();
      if (row.source && needsNoteLink(answer, row)) td.append(noteLink(row.source.path, ctx));
    }
    answer.columns.forEach((column, index) => {
      const value = row.cells[index]?.value ?? null;
      const isNumber = typeof value === "number" || (column.kind === "any" && numericValue(value) !== null);
      const td = el("td", isNumber ? "serat-query-num" : numeric(index));
      appendCell(td, answer, row, index, ctx);
      tr.append(td);
    });
    if (windowed) for (const td of tr.cells) cut(td);
    return tr;
  };
  const groupRow = (label: string): HTMLTableRowElement => {
    const tr = el("tr");
    const th = el("th", "serat-query-group", label);
    th.scope = "rowgroup";
    th.colSpan = columns;
    tr.append(th);
    return tr;
  };
  const bodies: Section[] = sections.map((section) => {
    const tbody = el("tbody");
    const lines: Section["lines"] = [];
    if (section.label !== null) {
      const label = `${section.label} (${count(section.rows.length)})`;
      tbody.setAttribute("aria-label", label);
      lines.push({ header: true, build: () => groupRow(label) });
    }
    const rows = isSorted(answer, ctx) ? sortRows(section.rows, answer, ctx.memory.sort!) : section.rows;
    for (const row of rows) lines.push({ header: false, build: () => tableRow(row) });
    return { tbody, lines };
  });
  const total = bodies.reduce((sum, body) => sum + body.lines.length, 0);
  wrap.append(out);
  if (total <= WINDOW_AFTER_LINES) {
    for (const { tbody, lines } of bodies) {
      // A group's heading is there at once; only rows wait for their chunk.
      for (const line of lines) {
        if (line.header) tbody.append(line.build());
        else addRow(ctx, tbody, line.build);
      }
      out.append(tbody);
    }
    return wrap;
  }
  windowed = true;
  wrap.classList.add("serat-query-windowed");
  out.setAttribute("aria-rowcount", String(total + 1));
  head.setAttribute("aria-rowindex", "1");
  out.append(sizer(answer, noteColumn, ctx), ...bodies.map((body) => body.tbody));
  const view = new RowWindow(wrap, out, bodies, columns, ctx.memory);
  if (ctx.later) for (const line of view.initial()) ctx.later.push(() => view.step(line));
  else view.fill();
  return wrap;
}

/** A windowed table's cells are one line, cut at a width: the cut is on a box inside the cell, since a
 * table cell takes no maximum width. */
function cut(td: HTMLTableCellElement): void {
  const content = el("div", "serat-query-cut");
  content.append(...td.childNodes);
  td.append(content);
}

/** The longest text a value can show, in characters. */
function textLength(value: QueryValue): number {
  if (value === null) return 0;
  if (Array.isArray(value)) return value.reduce<number>((sum, item) => sum + textLength(item) + 2, 0);
  const text = String(value);
  const wiki = WIKILINK.exec(text);
  if (!wiki) return text.length;
  const parsed = parseLinkInner(wiki[1]);
  return (parsed.display ?? parsed.target).length;
}

/** A collapsed row holding each column's longest text, so that columns do not change width as rows come
 * and go: it takes part in the width, not in the height, and nothing reads it. */
function sizer(answer: QueryAnswer, noteColumn: boolean, ctx: RenderContext): HTMLTableSectionElement {
  const body = el("tbody", "serat-query-sizer");
  body.setAttribute("aria-hidden", "true");
  const tr = body.insertRow();
  if (noteColumn) {
    let longest = "";
    for (const row of answer.rows) {
      const name = row.source && needsNoteLink(answer, row) ? fileName(row.source.path) : "";
      if (name.length > longest.length) longest = name;
    }
    tr.insertCell().textContent = longest;
  }
  answer.columns.forEach((column, index) => {
    let widest = answer.rows[0];
    let length = 0;
    for (const row of answer.rows) {
      const cell = row.cells[index];
      const found = textLength(cell?.value ?? null) || (uncoerced(cell, column.kind)?.raw.length ?? 0);
      if (found > length) [widest, length] = [row, found];
    }
    const built = document.createElement("td");
    appendCell(built, answer, widest, index, ctx);
    tr.insertCell().textContent = built.textContent;
  });
  for (const td of tr.cells) cut(td);
  return body;
}

function items(answer: QueryAnswer, rows: QueryRow[], ctx: RenderContext): HTMLUListElement {
  const ul = el("ul", "serat-query-list");
  for (const row of rows) {
    addRow(ctx, ul, () => {
      const li = el("li");
      li.append(summary(answer, row, ctx));
      return li;
    });
  }
  return ul;
}

function list(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const out = el("div");
  out.dataset.roving = "list";
  holds(out, answer.rows.length);
  if (!answer.view.grouped) {
    out.append(items(answer, answer.rows, ctx));
    return out;
  }
  for (const group of groups(answer.rows)) {
    const name = `${group.label} (${count(group.rows.length)})`;
    const ul = items(answer, group.rows, ctx);
    ul.setAttribute("aria-label", name);
    out.append(el("div", "serat-query-group", name), ul);
  }
  return out;
}

function board(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const out = el("div", "serat-query-board serat-query-scroll");
  out.dataset.roving = "board";
  const columns = groups(answer.rows);
  holds(out, Math.max(...columns.map((group) => group.rows.length)) + 1); // the tallest column and its name
  for (const group of columns) {
    const column = el("section", "serat-query-column");
    const name = `${group.label} (${count(group.rows.length)})`;
    column.setAttribute("aria-label", name);
    column.append(el("div", "serat-query-group", name), items(answer, group.rows, ctx));
    out.append(column);
  }
  return out;
}

function isoDay(value: QueryValue): string | null {
  // A date with a time lands on its day.
  return typeof value === "string" && /^\d{4}-(0[1-9]|1[0-2])-\d{2}($|T)/.test(value) ? value.slice(0, 10) : null;
}

/** The rows of one day: the first few, then a button that shows the rest in place. */
function dayRows(answer: QueryAnswer, rows: QueryRow[], date: string, ctx: RenderContext): Node[] {
  const open = ctx.memory.openDays.has(date);
  const out: Node[] = [items(answer, open ? rows : rows.slice(0, DAY_ROWS), ctx)];
  if (rows.length > DAY_ROWS) {
    out.push(
      button("serat-query-more", open ? "Show fewer" : `+${count(rows.length - DAY_ROWS)} more`, () => {
        if (open) ctx.memory.openDays.delete(date);
        else ctx.memory.openDays.add(date);
        ctx.redraw();
      }),
    );
  }
  return out;
}

/** A month grid, Monday first. Shows one month with rows at a time; the first shown is the current month
 * or the next one that has rows, else the last. Narrow, the same cells read as an agenda (stylesheet). */
function calendar(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const out = el("div", "serat-query-calendar");
  out.dataset.roving = "calendar";
  const byDay = new Map<string, QueryRow[]>();
  const undated: QueryRow[] = [];
  for (const row of answer.rows) {
    const day = isoDay(row.date);
    if (day === null) undated.push(row);
    else byDay.set(day, [...(byDay.get(day) ?? []), row]);
  }
  const months = [...new Set([...byDay.keys()].map((day) => day.slice(0, 7)))].sort();
  const now = new Date();
  const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
  if (months.length > 0) {
    let month = ctx.memory.month;
    if (month === null || !months.includes(month)) {
      month = ctx.memory.month = months.find((m) => m >= today.slice(0, 7)) ?? months[months.length - 1];
    }
    const at = months.indexOf(month);
    if (months.length > 1) {
      const nav = el("div", "serat-query-nav");
      for (const [label, step] of [["Earlier", -1], ["Later", 1]] as const) {
        const next = months[at + step];
        const move = button("", label, () => {
          if (next === undefined) return;
          ctx.memory.month = next;
          ctx.redraw();
        });
        // aria-disabled, not disabled: a disabled button would drop the keyboard focus it holds.
        move.setAttribute("aria-disabled", String(next === undefined));
        nav.append(move);
      }
      out.append(nav);
    }
    const [year, m] = month.split("-").map(Number);
    const tbl = el("table", "serat-query-month");
    tbl.setAttribute("role", "grid");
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
      const date = `${month}-${String(day).padStart(2, "0")}`;
      td.dataset.date = date;
      td.setAttribute("role", "gridcell");
      const number = el("div", "serat-query-day");
      const short = el("span", "serat-query-day-number", String(day));
      short.setAttribute("aria-hidden", "true");
      number.append(short, el("span", "serat-query-day-full", `${day} ${MONTHS[m - 1]} ${year}`));
      td.append(number);
      if (date === today) {
        td.className = "serat-query-today";
        td.setAttribute("aria-current", "date");
      }
      const rows = byDay.get(date);
      if (rows) td.append(...dayRows(answer, rows, date, ctx));
    }
    while (tr.cells.length < 7) tr.insertCell();
    // Each week is as tall as its fullest day (its number, its rows, `more`); then what is undated.
    let lines = undated.length + 3;
    for (const week of body.rows) {
      const busiest = Math.max(...[...week.cells].map((cell) => (ctx.memory.openDays.has(cell.dataset.date ?? "") ? byDay.get(cell.dataset.date!)!.length : Math.min(byDay.get(cell.dataset.date ?? "")?.length ?? 0, DAY_ROWS + 1))));
      lines += 1 + busiest;
    }
    holds(out, lines);
    out.append(tbl);
  }
  if (undated.length > 0) {
    const list = items(answer, undated, ctx);
    list.classList.add("serat-query-undated");
    out.append(el("div", "serat-query-note", `${rowsText(undated.length)} without a date`), list);
  }
  return out;
}

/** The text a card's cover falls back to: the row's naming value, else its file name. */
function title(answer: QueryAnswer, row: QueryRow): string {
  const value = row.cells[namingColumn(answer)]?.value ?? null;
  if (value === null) return row.source ? fileName(row.source.path) : "";
  const text = Array.isArray(value) ? value.join(", ") : String(value);
  const wiki = WIKILINK.exec(text);
  return wiki ? (parseLinkInner(wiki[1]).display ?? parseLinkInner(wiki[1]).target) : text;
}

/** The link targets that could be a card's cover, in column order. */
function coverCandidates(row: QueryRow): string[] {
  return row.cells.flatMap((cell) =>
    (Array.isArray(cell.value) ? cell.value : [cell.value]).flatMap((item) => {
      const wiki = typeof item === "string" ? WIKILINK.exec(item) : null;
      return wiki ? [parseLinkInner(wiki[1]).target] : [];
    }),
  );
}

function cards(answer: QueryAnswer, rows: QueryRow[], ctx: RenderContext): HTMLUListElement {
  const ul = el("ul", "serat-query-gallery");
  const card = (row: QueryRow): HTMLLIElement => {
    const li = el("li", "serat-query-card");
    const cover = el("div", "serat-query-cover");
    // Filled once the links are resolved (queryLinks.ts).
    cover.dataset.candidates = JSON.stringify(coverCandidates(row));
    cover.dataset.source = row.source?.path ?? "";
    const fallback = el("span", "serat-query-cover-title", title(answer, row));
    fallback.setAttribute("aria-hidden", "true");
    cover.append(fallback);
    li.append(cover, summary(answer, row, ctx));
    return li;
  };
  for (const row of rows) addRow(ctx, ul, () => card(row));
  return ul;
}

function gallery(answer: QueryAnswer, ctx: RenderContext): HTMLElement {
  const out = el("div");
  out.dataset.roving = "gallery";
  // A first guess, three 4:3 cards to a line; queryBlock.ts measures the cards once some are drawn.
  out.dataset.reserve = `calc((9em + 3 * var(--serat-type-ui-line)) * ${Math.ceil(answer.rows.length / 3)})`;
  if (!answer.view.grouped) out.append(cards(answer, answer.rows, ctx));
  else {
    for (const group of groups(answer.rows)) {
      const name = `${group.label} (${count(group.rows.length)})`;
      const ul = cards(answer, group.rows, ctx);
      ul.setAttribute("aria-label", name);
      out.append(el("div", "serat-query-group", name), ul);
    }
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
    case "gallery":
      return gallery(answer, ctx);
    default:
      return table(answer, ctx);
  }
}

/** The line of the block that holds the diagnostic, with its span underlined. `span` is in UTF-16 units. */
function excerpt(text: string, diagnostic: QueryDiagnostic): Node[] {
  const start = Math.min(diagnostic.span.start, text.length);
  const from = text.lastIndexOf("\n", start - 1) + 1;
  const newline = text.indexOf("\n", start);
  const to = newline < 0 ? text.length : newline;
  const end = Math.min(Math.max(diagnostic.span.end, start + 1), to);
  const line = start === 0 ? 1 : text.slice(0, start).split("\n").length;
  const column = [...text.slice(start === 0 ? 0 : from, start)].length + 1;
  const quoted = el("pre", "serat-query-excerpt");
  const head = start === 0 ? 0 : from;
  // Nothing to underline at the end of a line or of the input: one blank carries the mark.
  quoted.append(text.slice(head, start), el("span", "serat-query-underline", text.slice(start, end) || " "), text.slice(Math.max(end, start), to));
  return [el("div", "serat-query-note", `Line ${line}, column ${column}`), quoted];
}

function compileError(heading: string, diagnostics: QueryDiagnostic[], ctx: RenderContext): HTMLElement {
  const out = el("div", "serat-query-refusal");
  out.append(el("div", "", heading));
  for (const diagnostic of diagnostics) out.append(el("div", "", diagnostic.message), ...excerpt(ctx.text, diagnostic));
  const first = diagnostics[0];
  if (first) out.append(button("serat-query-edit", "Edit query", () => ctx.editQuery?.(first.span.start)));
  return out;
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

/** The block's body, the part of it that is the view, and the one line a screen reader hears when it changes. */
export function renderQueryState(state: QueryState, ctx: RenderContext): { body: Node[]; view: HTMLElement | null; announcement: string } {
  const body: Node[] = [];
  const error = state.error;
  const problems = refusal(state);
  const costly = error !== null && error !== "failed" && error.kind === "expensive";
  if (error !== null && error !== "failed" && error.kind === "sq_compile") body.push(compileError(problems[0], error.diagnostics, ctx));
  else for (const problem of problems) body.push(line("serat-query-refusal", problem, costly));
  const answer = state.answer;
  let shown: HTMLElement | null = null;
  if (answer) {
    for (const warning of answer.warnings) body.push(line("serat-query-warning", warningText(warning), warning.code === "expensive"));
    body.push((shown = view(answer, ctx)));
    // A windowed table can end between two rows with no scrollbar in sight, so it says how many there are.
    if (shown.classList.contains("serat-query-windowed") && !answer.truncated) body.push(el("div", "serat-query-note", rowsText(answer.rows.length)));
    if (answer.truncated) {
      const n = answer.rows.length;
      const rest = isSorted(answer, ctx) ? ", sorted among those shown. Add sort to the query to sort them all." : ". Narrow the query or add limit to choose which.";
      body.push(el("div", "serat-query-note", `Showing the first ${count(n)} of at least ${rowsText(n + 1)}${rest}`));
    }
  }
  const said =
    problems.length === 0
      ? [`Query result: ${answer?.truncated ? "first " : ""}${rowsText(answer?.rows.length ?? 0)}.`]
      : error !== null && error !== "failed" && error.kind === "sq_compile"
        ? problems.slice(0, 2)
        : [...problems];
  said.push(...(answer?.warnings ?? []).map(warningText));
  return { body, view: shown, announcement: said.join(" ") };
}
