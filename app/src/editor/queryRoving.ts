// Keyboard focus inside a query result (task #291; NFR-USE-01, docs/03-design/ui/query-block.md
// "Keyboard map"). The result is one Tab stop: one cell, card or item is tabbable and the arrows move it.
// In a windowed table (queryWindow.ts) places are counted over every line, drawn or not; the line that
// holds the tab stop is kept in the DOM, and moving to another draws it first.

import { rowWindows } from "@/editor/queryWindow";

type Matrix = Array<Array<HTMLElement | null>>;

export interface Kept {
  at: [number, number];
  /** Which link or button inside the item held focus, or -1 for the item itself. */
  control: number;
  /** A button outside the items (calendar months, `Edit query`), by position. */
  extra: number;
}

/** Stands for a cell of a line that is not in the DOM. Never attached. */
const UNDRAWN = document.createElement("td");

const list = <T extends Element>(root: ParentNode, selector: string): T[] => [...root.querySelectorAll<T>(selector)];
const visible = (node: HTMLElement): boolean => getComputedStyle(node).display !== "none";
const column = (items: HTMLElement[]): Matrix => items.map((item) => [item]);

/** The result's items by row and column; `null` is a place with nothing to focus. */
function matrix(body: HTMLElement): Matrix {
  const view = body.querySelector<HTMLElement>("[data-roving]");
  if (!view) return [];
  switch (view.dataset.roving) {
    case "table": {
      const cells = (tr: HTMLTableRowElement): HTMLElement[] => [...tr.cells].map((cell) => cell.querySelector<HTMLElement>(":scope > .serat-query-sort") ?? cell);
      const rows = rowWindows.get(view);
      if (!rows) return list<HTMLTableRowElement>(view, "tr").map(cells);
      const head = list<HTMLTableRowElement>(view, "thead tr").map(cells);
      return head.concat(
        Array.from({ length: rows.count }, (_, line) => {
          const tr = rows.row(line);
          return tr ? cells(tr) : Array<HTMLElement>(rows.isHeader(line) ? 1 : rows.columns).fill(UNDRAWN);
        }),
      );
    }
    case "calendar": {
      const weeks = list<HTMLTableRowElement>(view, "tbody tr");
      let days: Matrix = weeks.map((tr) => [...tr.cells].map((cell) => (cell.dataset.date ? cell : null)));
      // The narrow agenda lays rows out as blocks and hides empty days: one column of what is shown.
      if (weeks[0] && getComputedStyle(weeks[0]).display === "block") {
        days = column(days.flat().filter((cell): cell is HTMLElement => cell !== null && visible(cell)));
      }
      return [...days, ...column(list(view, "ul.serat-query-undated > li"))];
    }
    case "board": {
      const columns = list<HTMLElement>(view, "section").map((section) => list<HTMLElement>(section, "li"));
      const height = Math.max(0, ...columns.map((items) => items.length));
      return Array.from({ length: height }, (_, row) => columns.map((items) => items[row] ?? null));
    }
    case "gallery":
      return list<HTMLElement>(view, "ul").flatMap((ul) => {
        const cards = list<HTMLElement>(ul, "li");
        // As many columns as the first row of the grid holds.
        const width = cards.filter((card) => card.offsetTop === cards[0].offsetTop).length || 1;
        return Array.from({ length: Math.ceil(cards.length / width) }, (_, row) => cards.slice(row * width, (row + 1) * width));
      });
    default:
      return column(list(view, "li"));
  }
}

/** The links and buttons inside an item (none when the item is itself the button). */
const controls = (item: HTMLElement): HTMLElement[] => list<HTMLElement>(item, "a, button");

export class ResultFocus {
  private at: [number, number] = [0, 0];
  /** The column vertical movement aims for, across short rows. */
  private wanted = 0;
  /** Whether focus has ever been placed; until then a calendar starts on a day with rows. */
  private placed = false;

  constructor(private readonly body: HTMLElement) {}

  private position(grid: Matrix, node: Element): [number, number] | null {
    for (let r = 0; r < grid.length; r++) {
      const c = grid[r].findIndex((item) => item?.contains(node));
      if (c >= 0) return [r, c];
    }
    return null;
  }

  /** The item nearest to `[row, column]`. */
  private nearest(grid: Matrix, [row, col]: [number, number]): [number, number] | null {
    const rows = grid.map((_, r) => r).filter((r) => grid[r].some(Boolean));
    if (rows.length === 0) return null;
    const r = rows.reduce((best, next) => (Math.abs(next - row) < Math.abs(best - row) ? next : best));
    const cols = grid[r].flatMap((item, c) => (item ? [c] : []));
    return [r, cols.reduce((best, next) => (Math.abs(next - col) < Math.abs(best - col) ? next : best))];
  }

  private window() {
    const view = this.body.querySelector<HTMLElement>("[data-roving]");
    return view ? rowWindows.get(view) : undefined;
  }

  /** Makes exactly one item tabbable. */
  private apply(grid: Matrix): HTMLElement | null {
    let start = this.at;
    if (!this.placed) {
      const withRows = grid.flat().find((item) => item?.querySelector(":scope > ul"));
      if (withRows?.dataset.date) start = this.position(grid, withRows)!;
    }
    const at = this.nearest(grid, start);
    if (!at) return null;
    this.at = at;
    const rows = this.window();
    if (rows) {
      rows.pin(at[0] > 0 ? at[0] - 1 : null); // row 0 is the header
      grid = matrix(this.body);
    }
    for (const item of grid.flat()) {
      if (!item) continue;
      item.tabIndex = -1;
      for (const control of controls(item)) control.tabIndex = -1;
    }
    const target = grid[at[0]][at[1]]!;
    target.tabIndex = 0;
    return target;
  }

  private focus(grid: Matrix, at: [number, number]): void {
    this.at = at;
    this.placed = true;
    const rows = this.window();
    if (rows && at[0] > 0) {
      rows.reveal(at[0] - 1);
      grid = matrix(this.body);
    }
    this.apply(grid)?.focus();
  }

  private extras(): HTMLElement[] {
    return list<HTMLElement>(this.body, ".serat-query-nav button, .serat-query-edit");
  }

  /** Focuses the result; false when there is nothing in it to focus. */
  enter(): boolean {
    const grid = matrix(this.body);
    const target = this.apply(grid) ?? this.extras()[0];
    target?.focus();
    return !!target;
  }

  /** Focus landed on `node` (a click, a Tab): the tab stop follows it. */
  moved(node: HTMLElement): void {
    const grid = matrix(this.body);
    const at = this.position(grid, node);
    if (!at) return;
    this.at = at;
    this.wanted = at[1];
    this.placed = true;
    this.apply(grid);
  }

  /** Where focus is, before a redraw. */
  save(): Kept | null {
    const active = (this.body.getRootNode() as Document | ShadowRoot).activeElement as HTMLElement | null;
    if (!active || !this.body.contains(active)) return null;
    const grid = matrix(this.body);
    const at = this.position(grid, active);
    if (!at) return { at: this.at, control: -1, extra: this.extras().indexOf(active) };
    return { at, control: controls(grid[at[0]][at[1]]!).indexOf(active), extra: -1 };
  }

  /** After a redraw: the same row and column, or the nearest that exists. */
  restore(kept: Kept | null): void {
    const grid = matrix(this.body);
    if (kept) this.at = kept.at;
    const target = this.apply(grid);
    if (!kept) return;
    // A windowed table keeps the reader's place: a redraw must not scroll its box to the focused row.
    const options = { preventScroll: this.window() !== undefined };
    if (kept.extra >= 0) this.extras()[kept.extra]?.focus(options);
    else if (target) (controls(target)[kept.control] ?? target).focus(options);
  }

  /** Handles a key pressed on an item; false when the key is not the result's. */
  key(event: KeyboardEvent): boolean {
    const node = event.target as HTMLElement;
    const grid = matrix(this.body);
    const at = this.position(grid, node);
    if (!at || event.altKey || event.shiftKey) return false;
    const item = grid[at[0]][at[1]]!;
    const mod = event.ctrlKey || event.metaKey;
    if (node !== item) {
      // Among the links of one cell.
      const inside = controls(item);
      const next = event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : 0;
      if (next && !mod) {
        inside[inside.indexOf(node) + next]?.focus();
        return true;
      }
      if (event.key === "Escape") {
        item.focus();
        return true;
      }
      return false;
    }
    if (mod && event.key !== "Home" && event.key !== "End") return false;
    const linear = grid.every((row) => row.length === 1);
    const go = (to: [number, number] | null, keepColumn = false): true => {
      if (to) {
        if (!keepColumn) this.wanted = to[1];
        this.focus(grid, to);
      }
      return true;
    };
    const vertical = (step: number): true => {
      for (let r = at[0] + step; r >= 0 && r < grid.length; r += step) {
        const cols = grid[r].flatMap((cell, c) => (cell ? [c] : []));
        // A calendar or board keeps its column; a table's group row has one cell for all columns.
        const spanning = cols.length === 1 && grid[r].length === 1;
        const col = grid[r][this.wanted] ? this.wanted : spanning ? 0 : -1;
        if (col >= 0) return go([r, col], true);
        if (item.closest('[data-roving="gallery"]') && cols.length) return go([r, cols[cols.length - 1]], true);
      }
      return true;
    };
    const horizontal = (step: number): true => {
      for (let c = at[1] + step; c >= 0 && c < grid[at[0]].length; c += step) {
        if (grid[at[0]][c]) return go([at[0], c]);
      }
      return true;
    };
    const ends = (rows: number[], last: boolean): true => {
      for (const r of last ? [...rows].reverse() : rows) {
        const cols = grid[r].flatMap((cell, c) => (cell ? [c] : []));
        if (cols.length) return go([r, cols[last ? cols.length - 1 : 0]]);
      }
      return true;
    };
    const all = grid.map((_, r) => r);
    switch (event.key) {
      case "ArrowUp":
        return vertical(-1);
      case "ArrowDown":
        return vertical(1);
      case "ArrowLeft":
        return linear && item.tagName === "LI" ? vertical(-1) : horizontal(-1);
      case "ArrowRight":
        return linear && item.tagName === "LI" ? vertical(1) : horizontal(1);
      case "Home":
        return ends(mod ? all : [at[0]], false);
      case "End":
        return ends(mod ? all : [at[0]], true);
      case "Enter":
      case " ": {
        if (item.tagName === "BUTTON") return false; // a sort header: the button's own click
        if (event.key === " ") return true;
        const inside = controls(item);
        if (inside.length === 1) inside[0].click();
        else inside[0]?.focus();
        return true;
      }
      default:
        return false;
    }
  }
}
