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
