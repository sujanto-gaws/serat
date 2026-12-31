// Which surface a vault path opens in (FR-BIN-11, FR-BIN-12, FR-BIN-19, US-19). Extension-only and
// front-end-side: the authority on what the scheme will serve is `asset_info.viewable` / ADR-0017 step 5.
//
// This file is the one place that decides. Only a note reaches the text editor; everything else opens in
// the viewer pane, which shows a PDF or an image and says of the rest that it can't be previewed. A
// read-only text view (the open question for the owner, PRD v1.24) would be a further `OpenKind` for
// plain-text extensions, included in `hasViewer`, with its branch in ViewerHost.vue.

/** ADR-0017 §9: an image above this is not served (404), so the viewer does not even ask. */
export const IMAGE_SERVE_CAP = 64 * 1024 * 1024;

export type OpenKind = "pdf" | "image" | "note" | "other";

const IMAGE_EXT = new Set(["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg"]);

/** As serat-core's `extension()`: ASCII lower case, and a name that only starts with a dot has none. */
export function extensionOf(path: string): string {
  const name = path.slice(path.lastIndexOf("/") + 1);
  const dot = name.lastIndexOf(".");
  return dot <= 0 ? "" : name.slice(dot + 1).replace(/[A-Z]/g, (c) => c.toLowerCase());
}

export function openKind(path: string): OpenKind {
  const ext = extensionOf(path);
  // Exactly what serat-core's `is_markdown()` accepts.
  if (ext === "md" || ext === "markdown") return "note";
  if (ext === "pdf") return "pdf";
  if (IMAGE_EXT.has(ext)) return "image";
  return "other";
}

/** A Markdown note: the only kind of file presented as editable (FR-BIN-19). */
export function isNotePath(path: string): boolean {
  return openKind(path) === "note";
}

/** The pane can show the file's content, so opening it needs its bytes (and downloads an online-only one). */
export function hasViewer(path: string): boolean {
  const kind = openKind(path);
  return kind === "pdf" || kind === "image";
}

/** ADR-0005: the sidecar's name is the binary's full file name with `.md` appended, byte-exact. */
export function sidecarPathFor(assetPath: string): string {
  return `${assetPath}.md`;
}
