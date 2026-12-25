// The full text of a cut cell in a windowed query table (tasks #319 and #326; NFR-USE-01, FR-STR-10,
// docs/03-design/ui/query-block.md "Windowed tables"). The pointer gets a `title`, the keyboard a box under
// the cell. Nothing is measured until a cell is hovered or focused, so drawing and typing pay nothing.

/** A cell's content, when it is cut with an ellipsis. */
function cutContent(node: EventTarget | null): { cell: HTMLTableCellElement; content: HTMLElement } | null {
  const cell = node instanceof Element ? node.closest("td") : null;
  const content = cell?.querySelector<HTMLElement>(":scope > .serat-query-cut");
  return cell && content ? { cell, content } : null;
}

const isCut = (content: HTMLElement): boolean => content.scrollWidth > content.clientWidth;

/** The text of a cell as the eye reads it. */
function shownText(content: HTMLElement): string {
  const copy = content.cloneNode(true) as HTMLElement;
  for (const hidden of copy.querySelectorAll(".serat-query-hidden")) hidden.remove();
  return copy.textContent ?? "";
}

/** Watches the cells of the block at `root`. `close` shuts the box and says whether one was open. */
export function cellFullText(root: HTMLElement): { close(): boolean } {
  let box: HTMLElement | null = null;
  /** The cell that has the focus: it gets one box, so that one dismissed stays dismissed. */
  let focused: HTMLTableCellElement | null = null;
  let frame = 0;
  /** Where the table was scrolled to when the box opened. */
  let at = "";
  const position = (cell: Element): string => {
    const scroller = cell.closest(".serat-query-windowed");
    return scroller ? `${scroller.scrollTop} ${scroller.scrollLeft}` : "";
  };
  const close = (): boolean => {
    cancelAnimationFrame(frame);
    const open = box !== null;
    box?.remove();
    box = null;
    return open;
  };
  const open = (cell: HTMLTableCellElement, content: HTMLElement): void => {
    if (!cell.isConnected || !isCut(content)) return;
    box = document.createElement("div");
    box.className = "serat-query-full";
    box.setAttribute("aria-hidden", "true"); // the cell already holds the whole text
    box.textContent = shownText(content);
    // Under the cell, in the block's own box, so that the table's scroll box does not clip it.
    const outer = root.getBoundingClientRect();
    const under = cell.getBoundingClientRect();
    root.append(box);
    box.style.top = `${under.bottom - outer.top}px`;
    box.style.left = `${Math.max(Math.min(under.left - outer.left, outer.width - box.offsetWidth), 0)}px`;
    at = position(cell);
  };

  root.addEventListener("mouseover", (event) => {
    const found = cutContent(event.target);
    if (!found) return;
    if (isCut(found.content)) found.cell.title = shownText(found.content);
    else found.cell.removeAttribute("title");
  });
  root.addEventListener("focusin", (event) => {
    const found = cutContent(event.target);
    if (found && found.cell === focused) return;
    close();
    focused = found?.cell ?? null;
    // After the focus has scrolled the cell into view.
    if (found) frame = requestAnimationFrame(() => open(found.cell, found.content));
  });
  root.addEventListener("focusout", (event) => {
    if (focused && event.relatedTarget instanceof Node && focused.contains(event.relatedTarget)) return;
    close();
    focused = null;
  });
  root.addEventListener(
    "scroll",
    () => {
      if (box && focused && position(focused) !== at) close();
    },
    { capture: true, passive: true },
  );
  return { close };
}
