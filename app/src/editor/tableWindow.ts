// A long drawn table draws only the rows near the view (#458; editor.md, "Large tables"; NFR-PRF-02, NFR-USE-01;
// ADR-0006). Blank rows hold the room of the others. The column widths are taken once, from the header and the
// longest cells, and held until the editor's width changes. It has no scroll box of its own: the editor scrolls,
// and a row's height is what it turns out to be. Nothing here runs on a keystroke elsewhere beyond one look at
// where the table stands. Display only (C-03, C-04).
//
// The table never changes height inside CodeMirror's measure loop: after it has scrolled to a place, that loop
// anchors by the position it started from, and a height that changes then is added to the scroll position. So
// rows are drawn from a microtask or a frame, and CodeMirror is made to measure before and after.

import { ViewPlugin, type EditorView, type ViewUpdate } from "@codemirror/view";

/** A table of more body rows than this is windowed. */
export const WINDOW_AFTER_ROWS = 100;
/** Rows kept beyond each edge of the view. */
export const OVERSCAN = 6;
/** A row's height until one has been measured. */
const ROW_GUESS = 30;
/** Rows of the longest cells that set the column widths. */
const SIZERS = 3;
/** Rows spread over the table whose heights are taken with the widths, so that its height is nearly right at once. */
const SAMPLES = 12;

export interface TableSource {
  rows: readonly (readonly string[])[];
  /** A body row, drawn. `root` is the table it stands in. */
  build(cells: readonly string[], root: HTMLElement): HTMLTableRowElement;
}

/** What is kept while the widget stands, whether or not its DOM does. */
export interface TableMemory {
  /** The editor's text width the widths and heights were taken at. */
  at?: number;
  columns?: number[];
  width?: number;
  /** The count of `faces` the widths were taken at. */
  face?: number;
  heights: Map<number, number>;
  /** The height the whole table last had. */
  total?: number;
}

/** About how much of a cell's source is shown: enough to pick the longest. */
export function shownLength(cell: string): number {
  return cell
    .replace(/\[\[(?:[^[\]|]*\|)?([^[\]]*)\]\]/g, "$1")
    .replace(/\[([^[\]]*)\]\([^()]*\)/g, "$1")
    .replace(/[*_~=`\\]/g, "").length;
}

/** For each column the `SIZERS` cells with the most text, as rows. */
export function longestRows(rows: readonly (readonly string[])[], columns: number): string[][] {
  const best: Array<Array<[number, string]>> = Array.from({ length: columns }, () => []);
  for (const row of rows) {
    for (let c = 0; c < columns; c += 1) {
      const cell = row[c] ?? "";
      const list = best[c]!;
      if (list.length === SIZERS && cell.length <= list[SIZERS - 1]![0]) continue; // it cannot show more
      const length = shownLength(cell);
      let at = list.length;
      while (at > 0 && list[at - 1]![0] < length) at -= 1;
      list.splice(at, 0, [length, cell]);
      list.length = Math.min(list.length, SIZERS);
    }
  }
  return Array.from({ length: SIZERS }, (_, i) => best.map((list) => list[i]?.[1] ?? ""));
}

/** The rows `[from, to)` that stand between `top` and `bottom`, measured from the first row, and `OVERSCAN` more. */
export function rowsBetween(count: number, height: (row: number) => number, top: number, bottom: number): [number, number] {
  let at = 0;
  let from = 0;
  while (from < count - 1 && at + height(from) <= top) at += height(from++);
  let to = from;
  while (to < count && at < bottom) at += height(to++);
  return [Math.max(0, from - OVERSCAN), Math.min(count, Math.max(to, from + 1) + OVERSCAN)];
}

/** Text that may be drawn as a link. */
const MAY_LINK = /\[|<|@|:\/\/|www\./;

const live = new WeakMap<EditorView, Set<TableWindow>>();
/** How many times a face has arrived: a table drawn before the latest, in the DOM then or not, is measured again. */
const faces = new WeakMap<EditorView, number>();

/** Has CodeMirror measure, and apply a scroll it still owes, now. `coordsAtPos` reads the layout, which does that. */
function measureNow(view: EditorView): void {
  view.requestMeasure();
  view.coordsAtPos(view.viewport.from);
}

class TableWindow {
  private readonly built = new Map<number, HTMLTableRowElement>();
  private readonly spacers: HTMLTableRowElement[] = [];
  private readonly body: HTMLTableSectionElement;
  private readonly columns: number;
  private average = ROW_GUESS;
  private focused: number | null = null;
  /** The row being read, drawn through an update whatever the estimates say, so that it can be held in place. */
  private reading: number | null = null;
  private frame = 0;
  /** Where the table stood and what held the focus at the last draw: while neither moves, nothing is done. */
  private drawn = "";
  private observer: ResizeObserver | null = null;

  constructor(
    private readonly view: EditorView,
    private readonly table: HTMLTableElement,
    private readonly source: TableSource,
    private readonly memory: TableMemory,
  ) {
    // A row may have more cells than the header.
    this.columns = source.rows.reduce((most, row) => Math.max(most, row.length), table.tHead?.rows[0]?.cells.length ?? 1);
    this.body = table.tBodies[0] ?? table.appendChild(document.createElement("tbody"));
    table.setAttribute("aria-rowcount", String(source.rows.length + 1));
    table.tHead?.rows[0]?.setAttribute("aria-rowindex", "1");
    this.retake();
    if (memory.columns) this.hold();
    this.averageHeights();
    // Before it is in the document: the first rows, so that it is never empty.
    this.draw(0, Math.min(source.rows.length, 2 * OVERSCAN));
    view.scrollDOM.addEventListener("scroll", this.schedule, { passive: true });
    table.addEventListener("focusin", this.onFocus);
    table.addEventListener("focusout", this.onBlur);
    if (typeof ResizeObserver !== "undefined") {
      this.observer = new ResizeObserver(this.schedule);
      this.observer.observe(view.scrollDOM);
    }
    let all = live.get(view);
    if (!all) live.set(view, (all = new Set()));
    all.add(this);
    // After what is drawing the widget is done, and before the frame is painted.
    queueMicrotask(() => this.update());
  }

  destroy(): void {
    live.get(this.view)?.delete(this);
    this.view.scrollDOM.removeEventListener("scroll", this.schedule);
    this.observer?.disconnect();
    if (this.frame) cancelAnimationFrame(this.frame);
    this.frame = -1;
  }

  /** In the frame of what moved the table, and not in the event that did. */
  readonly schedule = (): void => {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.update();
    });
  };

  /** Looks again: a face has arrived. */
  forget(): void {
    this.drawn = "";
    this.schedule();
  }

  private readonly onFocus = (event: FocusEvent): void => {
    const row = (event.target as Element).closest("tr");
    const index = Number(row?.getAttribute("aria-rowindex") ?? 0) - 2;
    this.focused = index >= 0 ? index : null;
    if (this.focused !== null) this.schedule();
  };

  private readonly onBlur = (event: FocusEvent): void => {
    // The window losing the focus leaves the row's element the active one.
    if ((this.table.getRootNode() as Document | ShadowRoot).activeElement === event.target) return;
    if (!this.table.contains(event.relatedTarget as Node | null)) this.focused = null;
  };

  private row(index: number): HTMLTableRowElement {
    let row = this.built.get(index);
    if (!row) {
      row = this.source.build(this.source.rows[index]!, this.table);
      row.setAttribute("aria-rowindex", String(index + 2));
      this.built.set(index, row);
    }
    return row;
  }

  private spacer(at: number, height: number): HTMLTableRowElement {
    let row = this.spacers[at];
    if (!row) {
      row = document.createElement("tr");
      row.className = "serat-table-spacer";
      row.setAttribute("aria-hidden", "true");
      row.appendChild(document.createElement("td")).colSpan = this.columns;
      this.spacers[at] = row;
    }
    row.cells[0]!.style.height = `${height}px`;
    return row;
  }

  private readonly height = (index: number): number => this.memory.heights.get(index) ?? this.average;

  private room(from: number, to: number): number {
    let sum = 0;
    for (let i = from; i < to; i += 1) sum += this.height(i);
    return sum;
  }

  /** The rows that stay whatever is in view: the one with the focus, and the nearest with a link on each side of
   * it, so that `Tab` from link to link goes on through the table. */
  private pinned(): number[] {
    const reading = this.reading === null ? [] : [this.reading];
    const at = this.focused;
    if (at === null) return reading;
    const rows = [at, ...reading];
    for (const step of [-1, 1]) {
      for (let i = at + step; i >= 0 && i < this.source.rows.length; i += step) {
        if (!this.source.rows[i]!.some((cell) => MAY_LINK.test(cell)) || !this.row(i).querySelector("a")) continue;
        rows.push(i);
        break;
      }
    }
    return rows;
  }

  /** Puts rows `[from, to)` and the pinned ones in the body, spacers between. A row that stays is not moved, so it
   * keeps the focus. */
  private draw(from: number, to: number): void {
    const wanted = new Set(this.pinned());
    for (let i = from; i < to; i += 1) wanted.add(i);
    const nodes: HTMLTableRowElement[] = [];
    let next = 0;
    let gaps = 0;
    for (const index of [...wanted].sort((a, b) => a - b)) {
      if (index > next) nodes.push(this.spacer(gaps++, this.room(next, index)));
      nodes.push(this.row(index));
      next = index + 1;
    }
    if (next < this.source.rows.length) nodes.push(this.spacer(gaps++, this.room(next, this.source.rows.length)));
    // The spacers go out first: what stays is then rows in their order, and none of them is moved.
    const keep = new Set<Node>(nodes);
    for (const child of Array.from(this.body.children)) {
      if (!keep.has(child) || !child.hasAttribute("aria-rowindex")) child.remove();
    }
    let after: ChildNode | null = this.body.firstChild;
    for (const node of nodes) {
      if (node === after) after = node.nextSibling;
      else this.body.insertBefore(node, after);
    }
  }

  /** Takes the heights of the rows drawn. True if one was new or different. */
  private learn(): boolean {
    let changed = false;
    for (const row of Array.from(this.body.rows)) {
      const index = Number(row.getAttribute("aria-rowindex") ?? 0) - 2;
      const height = index < 0 ? 0 : row.getBoundingClientRect().height;
      if (height && this.memory.heights.get(index) !== height) {
        this.memory.heights.set(index, height);
        changed = true;
      }
    }
    if (changed) this.averageHeights();
    return changed;
  }

  private averageHeights(): void {
    if (this.memory.heights.size === 0) return;
    let sum = 0;
    for (const height of this.memory.heights.values()) sum += height;
    this.average = sum / this.memory.heights.size;
  }

  /** Widths are taken again when the editor's text is wider or narrower than when they were, or a face has arrived
   * since. */
  private retake(): void {
    const at = this.view.contentDOM.clientWidth;
    if (!this.memory.columns || !at || (this.memory.at === at && this.memory.face === faces.get(this.view))) return;
    delete this.memory.columns;
    this.memory.heights.clear();
    this.table.style.tableLayout = "";
    this.table.style.width = "";
    this.table.querySelector(":scope > colgroup")?.remove();
  }

  private hold(): void {
    const group = document.createElement("colgroup");
    for (const width of this.memory.columns!) group.appendChild(document.createElement("col")).style.width = `${width}px`;
    this.table.querySelector(":scope > colgroup")?.remove();
    this.table.prepend(group);
    this.table.style.tableLayout = "fixed";
    this.table.style.width = `${this.memory.width}px`;
  }

  /** Lays the header and the longest cells out as the whole table would be, and holds the widths that gives. */
  private size(): void {
    if (!this.table.getBoundingClientRect().width) return; // not laid out
    const sizing = longestRows(this.source.rows, this.columns).map((cells) => this.source.build(cells, this.table));
    this.body.replaceChildren(...sizing);
    const header = this.table.tHead?.rows[0] ?? sizing[0]!;
    const widest = header.cells.length < this.columns && sizing[0] ? sizing[0] : header;
    const columns = Array.from(widest.cells, (cell) => cell.getBoundingClientRect().width);
    const width = this.table.getBoundingClientRect().width;
    this.body.replaceChildren();
    this.memory.columns = columns;
    this.memory.width = width;
    this.memory.at = this.view.contentDOM.clientWidth;
    this.memory.face = faces.get(this.view);
    this.hold();
    const step = Math.max(1, Math.floor(this.source.rows.length / SAMPLES));
    const samples: number[] = [];
    for (let i = Math.floor(step / 2); i < this.source.rows.length; i += step) samples.push(i);
    this.body.replaceChildren(...samples.map((i) => this.row(i)));
    this.learn();
    this.body.replaceChildren();
  }

  private update(): void {
    if (this.frame < 0 || !this.table.isConnected) return;
    const scroller = this.view.scrollDOM;
    const edge = scroller.getBoundingClientRect();
    const top = Math.max(edge.top, 0);
    const bottom = Math.min(edge.bottom, window.innerHeight);
    const box = this.table.getBoundingClientRect();
    const stands = `${box.top}|${top}|${bottom}|${this.view.contentDOM.clientWidth}|${this.focused}`;
    if (stands === this.drawn) return;
    const held = (this.table.getRootNode() as Document | ShadowRoot).activeElement as HTMLElement | null;
    const laidOut = box.width > 0;
    // A scroll CodeMirror still owes is applied first: it is not a move to undo below.
    if (laidOut) measureNow(this.view);
    if (this.frame < 0 || !this.table.isConnected) return;

    let resized = false;
    // A correction can move other rows into view: look again until the rows drawn are the ones that stand there.
    let range = "";
    for (let pass = 0; pass < 4; pass += 1) {
      const now = this.table.getBoundingClientRect();
      // The place being read: the first row wholly in view, else what follows the table, if that is in view.
      let anchor: HTMLTableRowElement | null = null;
      let was = now.bottom;
      for (const row of Array.from(this.body.rows)) {
        if (!row.hasAttribute("aria-rowindex")) continue;
        const at = row.getBoundingClientRect().top;
        if (at >= top && at < bottom) {
          anchor = row;
          was = at;
          break;
        }
      }
      this.reading = anchor ? Number(anchor.getAttribute("aria-rowindex")) - 2 : null;
      // Sizing takes the rows out: the box holds the room meanwhile, so that the browser cannot pull the view up.
      // A cheap guard: the correction below puts the place back in the cases tried without it.
      const box = this.table.parentElement!;
      if (pass === 0) {
        box.style.minHeight = `${box.getBoundingClientRect().height}px`;
        this.retake();
        resized = !this.memory.columns;
        if (resized) {
          const focused = this.focused; // the rows go out for a moment, and the focus with them
          this.size();
          this.focused = focused;
        }
      }
      const start = this.body.getBoundingClientRect().top;
      const [from, to] = rowsBetween(this.source.rows.length, this.height, top - start, bottom - start);
      const same = range === `${from}:${to}`;
      if (!same) {
        range = `${from}:${to}`;
        this.draw(from, to);
        if (this.learn()) this.draw(from, to);
      }
      box.style.minHeight = "";
      if (same || !laidOut) break;
      // CodeMirror takes up the new height, and moves the view itself where its own place is below the table.
      measureNow(this.view);
      if (this.frame < 0 || !this.table.isConnected) return;
      // What it left is corrected here: a change above the place being read, in the table or, with the table wholly
      // above the view, before what follows it. A table that starts in view has nothing above it to correct.
      const after = this.table.getBoundingClientRect();
      // Wholly above, that is only when the widths were just taken again: CodeMirror left the first change. In a
      // plain scroll it keeps the place itself.
      if ((now.bottom > top || resized) && now.top < top && (anchor?.isConnected || (!anchor && now.bottom < bottom))) {
        const is = anchor ? anchor.getBoundingClientRect().top : after.bottom;
        if (Math.abs(is - was) >= 0.5) {
          scroller.scrollTop += is - was;
          measureNow(this.view);
          if (this.frame < 0 || !this.table.isConnected) return;
        }
      }
    }

    this.reading = null;
    // Sizing takes every row out for a moment.
    if (resized && held && this.table.contains(held)) held.focus({ preventScroll: true });
    const after = this.table.getBoundingClientRect();
    this.memory.total = this.table.offsetHeight || undefined;
    // Not yet sized (not laid out) is not a place to keep.
    this.drawn = this.memory.columns ? `${after.top}|${top}|${bottom}|${this.view.contentDOM.clientWidth}|${this.focused}` : "";
  }
}

const windows = new WeakMap<HTMLElement, TableWindow>();

export function windowTable(view: EditorView, table: HTMLTableElement, source: TableSource, memory: TableMemory): void {
  windows.set(table, new TableWindow(view, table, source, memory));
}

/** Every long table takes its widths and row heights again. */
export function retakeTables(view: EditorView): void {
  faces.set(view, (faces.get(view) ?? 0) + 1);
  for (const table of live.get(view) ?? []) table.forget();
}

export function releaseTable(table: HTMLElement): void {
  windows.get(table)?.destroy();
  windows.delete(table);
}

/** What moves a table without a scroll: lines added or taken above it, a fold, a resize. */
export const tableWindows = ViewPlugin.fromClass(
  class {
    update(update: ViewUpdate): void {
      if (!update.geometryChanged && !update.viewportChanged) return;
      for (const table of live.get(update.view) ?? []) table.schedule();
    }
  },
);
