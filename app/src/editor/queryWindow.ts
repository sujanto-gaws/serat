// The windowed body of a long query table (task #319; NFR-PRF-02, FR-STR-10, US-13, goal 2,
// docs/03-design/ui/query-block.md "Long tables"). Only the lines in view, a few beyond them and the line
// that holds the keyboard are in the DOM; spacers hold the room of the rest. Every line is one row high.
// Display only (C-03, C-04).

/** A table of more lines than this is windowed. */
export const WINDOW_AFTER_LINES = 30;
/** Lines kept beyond each edge of what is in view. */
export const OVERSCAN = 6;
/** A row's height and the lines in view until they can be measured (the block not yet laid out). */
const ROW_GUESS = 23;
const LINES_GUESS = 18;

/** One table line: a row of the answer, or the heading of a group. */
export interface Line {
  header: boolean;
  build(): HTMLTableRowElement;
}

export interface Section {
  tbody: HTMLTableSectionElement;
  lines: Line[];
}

/** What a window keeps between draws of the same block. */
export interface ScrollMemory {
  scroll?: number;
  rowHeight?: number;
}

/** The window of each windowed result, by its `[data-roving]` element. */
export const rowWindows = new WeakMap<HTMLElement, RowWindow>();

export class RowWindow {
  /** Told of every row as it enters the DOM. */
  onInsert: ((row: HTMLTableRowElement) => void) | null = null;
  readonly count: number;
  private readonly lines: Line[];
  private readonly built = new Map<number, HTMLTableRowElement>();
  /** The line that stays in the DOM wherever the window is: it holds the tab stop. */
  private pinned: number | null = null;
  private start = 0;
  private end = 0;
  private height: number;
  private measured: boolean;
  private frame = 0;
  /** The height of the box and of the header, read once when laid out and again only when they resize: a
   * scroll frame reads no layout but the scroll position. 0: not known. */
  private box = 0;
  private head = 0;
  /** False while a chunked draw is filling the window. */
  private whole = false;

  constructor(
    private readonly wrap: HTMLElement,
    private readonly table: HTMLTableElement,
    private readonly sections: Section[],
    /** Cells to a row. */
    readonly columns: number,
    private readonly memory: ScrollMemory,
  ) {
    this.lines = sections.flatMap((section) => section.lines);
    this.count = this.lines.length;
    this.height = memory.rowHeight ?? ROW_GUESS;
    this.measured = memory.rowHeight !== undefined;
    if (this.measured) table.style.setProperty("--query-row", `${this.height}px`);
    rowWindows.set(wrap, this);
    wrap.addEventListener(
      "scroll",
      () => {
        this.frame ||= requestAnimationFrame(() => {
          this.frame = 0;
          if (!wrap.isConnected) return;
          memory.scroll = wrap.scrollTop;
          this.update();
        });
      },
      { passive: true },
    );
    if (typeof ResizeObserver !== "undefined") {
      const observer = new ResizeObserver(() => this.resized());
      observer.observe(wrap);
      // A header cell is one line high, so it changes with the text size.
      const header = table.tHead?.rows[0]?.cells[0];
      if (header) observer.observe(header);
    }
    this.range();
    this.sync();
  }

  private measureBox(): void {
    if (!this.wrap.isConnected) return;
    this.box ||= this.wrap.clientHeight;
    this.head ||= this.table.tHead?.offsetHeight ?? 0;
  }

  /** The height the lines have to show in. */
  private room(): number {
    this.measureBox();
    return this.box > this.head ? this.box - this.head : LINES_GUESS * this.height;
  }

  /** The box or the header changed size. A header of another height is another text size, so the row
   * height is taken again. */
  private resized(): void {
    if (!this.wrap.isConnected) return;
    const box = this.wrap.clientHeight;
    const head = this.table.tHead?.offsetHeight ?? 0;
    if (!box || (box === this.box && head === this.head)) return;
    const text = this.head !== 0 && head !== this.head;
    this.box = box;
    this.head = head;
    const line = this.wrap.scrollTop / this.height; // the reader's place, in rows
    if (text && this.measured) {
      this.measured = false;
      delete this.memory.rowHeight;
      this.table.style.removeProperty("--query-row"); // rows take their own height until measured
    }
    const { start, end } = this;
    this.range();
    // The first report, and any other that moves nothing, must not touch the table: it arrives in the
    // frame that first paints it.
    if (!text && start === this.start && end === this.end) return;
    this.settle();
    this.measure();
    if (!text) return;
    this.wrap.scrollTop = this.memory.scroll = line * this.height;
    this.settle();
  }

  /** The window for where the table now is; filled, unless a chunked draw is doing that. */
  private settle(): void {
    this.range();
    if (this.whole) this.fill();
    else this.sync();
  }

  /** The lines in view now, with the overscan. */
  private range(): void {
    const top = this.wrap.isConnected ? this.wrap.scrollTop : (this.memory.scroll ?? 0);
    const view = this.room();
    const first = Math.min(Math.floor(top / this.height), Math.max(this.count - Math.ceil(view / this.height), 0));
    this.start = Math.max(first - OVERSCAN, 0);
    this.end = Math.min(first + Math.ceil(view / this.height) + 1 + OVERSCAN, this.count);
  }

  /** The lines a first draw has to build. */
  initial(): number[] {
    return Array.from({ length: this.end - this.start }, (_, i) => this.start + i);
  }

  private wanted(line: number): boolean {
    return line === this.pinned || (line >= this.start && line < this.end);
  }

  private make(line: number): void {
    if (this.built.has(line)) return;
    const row = this.lines[line].build();
    row.dataset.line = String(line);
    row.setAttribute("aria-rowindex", String(line + 2)); // 1 is the header
    // The result is one Tab stop: nothing here is tabbable until the roving focus says so.
    for (const node of row.querySelectorAll<HTMLElement>("th, td, a, button")) node.tabIndex = -1;
    this.built.set(line, row);
  }

  /** Builds one line of a chunked first draw. */
  step(line: number): void {
    if (!this.wanted(line)) return;
    this.make(line);
    this.sync();
    this.measure();
  }

  /** Builds whatever the window lacks. */
  fill(): void {
    for (let line = this.start; line < this.end; line++) this.make(line);
    if (this.pinned !== null) this.make(this.pinned);
    this.sync();
  }

  /** Follows the scroll position: the window moves and is filled. */
  update(): void {
    this.range();
    this.fill();
    this.measure();
  }

  /** Takes the row height, once, from the first row that has one. */
  private measure(): void {
    if (this.measured) return;
    const height = [...this.built.values()].find((row) => row.isConnected)?.offsetHeight;
    if (!height) return;
    this.measured = true;
    this.memory.rowHeight = this.height = height;
    this.table.style.setProperty("--query-row", `${height}px`);
    this.settle(); // the spacers and the window, at the true height
  }

  /** Puts the reader's place back, once the table is laid out. With `whole`, the window is then filled;
   * without, a chunked draw is filling it and nothing is built here. */
  attach(whole: boolean): void {
    this.whole = whole;
    let placed = false;
    const place = (): void => {
      if (!this.wrap.isConnected || placed) return;
      placed = true;
      if (this.memory.scroll) this.wrap.scrollTop = this.memory.scroll;
    };
    place();
    if (whole && placed) this.update();
    requestAnimationFrame(() => {
      // Placed only now if the table was not laid out before, and not over a scroll made since.
      if (!placed && this.wrap.scrollTop === 0) place();
      if (whole && this.wrap.isConnected) this.update();
    });
  }

  /** The line's row, when it is in the DOM. */
  row(line: number): HTMLTableRowElement | undefined {
    const row = this.built.get(line);
    return row?.parentElement ? row : undefined;
  }

  isHeader(line: number): boolean {
    return this.lines[line].header;
  }

  /** Keeps `line` in the DOM without scrolling to it; null keeps none. */
  pin(line: number | null): void {
    this.pinned = line;
    if (line !== null) this.make(line);
    this.sync();
  }

  /** Scrolls `line` into view below the header, and draws what is there. */
  reveal(line: number): void {
    const room = this.room();
    const top = line * this.height;
    if (top < this.wrap.scrollTop) this.wrap.scrollTop = top;
    else if (top + this.height > this.wrap.scrollTop + room) this.wrap.scrollTop = top + this.height - room;
    this.memory.scroll = this.wrap.scrollTop;
    this.pinned = line;
    this.update();
  }

  private spacer(lines: number): HTMLTableRowElement {
    const row = document.createElement("tr");
    row.className = "serat-query-spacer";
    row.setAttribute("aria-hidden", "true");
    const cell = row.insertCell();
    cell.colSpan = this.columns;
    cell.style.height = `${lines * this.height}px`;
    return row;
  }

  /** Makes each body hold its wanted rows, spacers between. A row that stays is never moved, so it keeps
   * the focus it has. */
  private sync(): void {
    for (const line of this.built.keys()) {
      if (!this.wanted(line)) this.built.delete(line);
    }
    const kept = [...this.built.keys()].sort((a, b) => a - b);
    let from = 0;
    for (const { tbody, lines } of this.sections) {
      const to = from + lines.length;
      const next: HTMLTableRowElement[] = [];
      let at = from;
      for (const line of kept) {
        if (line < from || line >= to) continue;
        if (line > at) next.push(this.spacer(line - at));
        next.push(this.built.get(line)!);
        at = line + 1;
      }
      if (to > at) next.push(this.spacer(to - at));
      const staying = new Set<Element>(next);
      for (const child of [...tbody.children]) {
        if (!staying.has(child)) child.remove();
      }
      next.forEach((row, i) => {
        if (tbody.children[i] === row) return;
        tbody.insertBefore(row, tbody.children[i] ?? null);
        if (row.dataset.line !== undefined) this.onInsert?.(row);
      });
      from = to;
    }
  }
}
