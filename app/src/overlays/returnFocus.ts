/**
 * Puts focus back where an overlay was opened from (#419, NFR-USE-01). `false` where it cannot go, which the
 * host then settles: with the caret in the editor the document names the editor's shadow host, which takes no
 * focus itself (the host has the editor's own `focus()`), and an element that is hidden by now, or `<body>`,
 * takes none either.
 */
export function returnFocus(origin: HTMLElement | null): boolean {
  if (!origin?.isConnected || origin.shadowRoot) return false;
  origin.focus();
  return document.activeElement === origin;
}

/**
 * A strip panel's way back to where it was opened from (components.md, "Where focus returns from a strip
 * panel"). The editor is asked through the host. `false` when the origin is gone, takes no focus, or nothing
 * had focus: the panel then uses its strip button, and after that its own fallback.
 */
export function returnFromPanel(origin: HTMLElement | null, focusDocument: () => void): boolean {
  if (origin?.isConnected && origin.shadowRoot) {
    focusDocument();
    return true;
  }
  return origin !== document.body && returnFocus(origin);
}

/**
 * A press outside has closed a panel that had the focus. The browser then focuses what was pressed; where that
 * takes no focus, `giveBack` returns it as `Esc` would, so that typing still goes somewhere (#421). After a
 * timeout, not a tick: the browser moves focus only when the press has been dispatched.
 */
export function returnAfterPress(giveBack: () => void): void {
  setTimeout(() => {
    const at = document.activeElement;
    // A panel that fades out is inert and keeps the focus until the next frame, if the press moved it nowhere:
    // a link of a query result, which cancels the press, or the scrollbar of a box that takes no focus.
    if (!at || at === document.body || at.closest("[inert]")) giveBack();
  });
}
