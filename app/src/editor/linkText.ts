// How the text of `[[..]]` and `![[..]]` is read: the one place in the front end (tasks #414, #415; FR-NAV-01,
// FR-NAV-04, FR-EDT-02, NFR-CMP-01; C-01; architecture.md §9.3, "Ruling (task #415)"). It follows the index's
// reading (crates/serat-parse/src/wikilinks.rs), and bench/compat/corpus/link-reading.json is the list both are
// checked against. Nothing here rewrites what is written. No imports, so that the preview renderer, the editor's
// parser and the completion can all use it.

export interface ParsedLink {
  /** What is named: the text before the `|`, trimmed, without the backslash of a `\|`. `resolve_links` takes it. */
  target: string;
  /** Note part, before any `#` or `^`, as the index stores it. Empty for `[[#Heading]]`. */
  note: string;
  /** `Heading`, `A#B` or `^id`; null when there is no subpath. */
  subpath: string | null;
  /** The text after the `|`, trimmed; null when there is none or it is empty. */
  display: string | null;
}

/**
 * Where the `]]` closing a link stands in `text`, searched from `from`, the first character inside it; -1 if there
 * is none, or if a `[` comes first (`[[a [[b]]` is a link to `b`). Stopping there also keeps the search linear.
 */
export function closeOfLink(text: string, from: number): number {
  for (let i = from; i + 1 < text.length; i++) {
    if (text[i] === "[") return -1;
    if (text[i] === "]" && text[i + 1] === "]") return i;
  }
  return -1;
}

/**
 * The inside of `text` where it is one link or embed and nothing else, as a value in a query's answer is; null
 * otherwise.
 */
export function wholeLink(text: string): string | null {
  const open = text.startsWith("![[") ? 3 : text.startsWith("[[") ? 2 : 0;
  if (!open || text.includes("\n")) return null;
  const close = closeOfLink(text, open);
  return close > open && close + 2 === text.length ? text.slice(open, close) : null;
}

/** Unicode `White_Space`, which is what the index trims; `String.trim` takes a byte order mark too. */
const SPACE = /\p{White_Space}/u;
function trimEnd(text: string): string {
  let end = text.length;
  while (end > 0 && SPACE.test(text[end - 1]!)) end -= 1;
  return text.slice(0, end);
}
function trim(text: string): string {
  let start = 0;
  while (start < text.length && SPACE.test(text[start]!)) start += 1;
  return trimEnd(text.slice(start));
}

/** Reads the text between the brackets. */
export function readLink(inner: string): ParsedLink {
  const text = inner.includes("\r") ? inner.replace(/\r\n?/g, "\n") : inner;
  const bar = text.indexOf("|");
  let named = bar >= 0 ? text.slice(0, bar) : text;
  // A table cell writes the pipe as `\|`, and that backslash is no part of the name, in a table or out of one.
  if (bar >= 0 && named.endsWith("\\")) named = named.slice(0, -1);
  const display = bar >= 0 ? trim(text.slice(bar + 1)) || null : null;
  const target = trim(named);
  const hash = target.indexOf("#");
  if (hash >= 0) return { target, note: trimEnd(target.slice(0, hash)), subpath: target.slice(hash + 1), display };
  // Without a `#`, the first `^` starts a block id.
  const caret = target.indexOf("^");
  if (caret >= 0) return { target, note: trimEnd(target.slice(0, caret)), subpath: target.slice(caret), display };
  return { target, note: target, subpath: null, display };
}

// Writing a link (task #436; FR-EDT-03, FR-NAV-04, NFR-CMP-01; architecture.md §9.3, "Ruling (task #436)"):
// Serat writes a link only if its own reader reads it back as that file. Everything that writes one comes here,
// and bench/compat/corpus/link-writing.json is what the index is checked against.

/** A file a link is to name. */
export interface LinkFile {
  /** Vault-relative path. */
  path: string;
  /** A Markdown note: it may be named without `.md`. */
  note: boolean;
  /** The form to try first: a switcher result's `link_text`. */
  first?: string;
}

/** Why no link is written. */
export interface Refusal {
  /** The short phrase of `ui/screens/editor.md`, *A link that cannot be written*. */
  reason: string;
  cause: "name" | "folder" | "heading" | "unconfirmed";
}

/** What a row dragged from the tree carries for the editor, beside the `text/plain` other programs take. */
export const FILE_DRAG = "application/x-serat-file";

const EMBEDDED = /\.(png|jpe?g|gif|webp|avif|bmp|svg|pdf)$/i;

/** The file's name as the tree shows it: a note's without `.md`. */
export function linkName(file: LinkFile): string {
  const name = file.path.slice(file.path.lastIndexOf("/") + 1);
  return file.note ? name.replace(/\.md$/i, "") : name;
}

/** Whether the reader takes all of `inner` as one link that names `form`, with no heading, block or text. */
function readsAs(form: string): boolean {
  if (form === "" || /[\r\n]/.test(form) || closeOfLink(`${form}]]`, 0) !== form.length) return false;
  const read = readLink(form);
  return read.note === form && read.subpath === null && read.display === null;
}

/** The forms of a link to `file` that read back, in the order in which they are preferred. */
export function linkForms(file: LinkFile): string[] {
  const name = file.path.slice(file.path.lastIndexOf("/") + 1);
  const bare = (text: string): string[] => (file.note ? [text.replace(/\.md$/i, ""), text] : [text]);
  const forms = [...(file.first === undefined ? [] : [file.first]), ...bare(name), ...bare(file.path)];
  return [...new Set(forms)].filter(readsAs);
}

/** The first sign that stands in the way in `text`, among `signs`; null if none does. */
function firstSign(text: string, signs: readonly string[]): string | null {
  let found: string | null = null;
  let at = text.length;
  for (const sign of signs) {
    const i = text.indexOf(sign);
    if (i >= 0 && i < at) [found, at] = [sign, i];
  }
  return found;
}

const NAME_SIGNS = ["#", "^", "|", "[", "]]"];

/** What stands in the way in one part of a path, said of `whose` name it is. */
function partReason(part: string, inSign: string, whose: string): string | null {
  if (SPACE.test(part[0] ?? "")) return `${whose} starts with a space`;
  const sign = firstSign(part, NAME_SIGNS);
  if (sign) return `${sign} in ${inSign}`;
  return SPACE.test(part[part.length - 1] ?? "") ? `${whose} ends with a space` : null;
}

/** Why none of the forms could be written: the name's fault, a folder's, or nobody's that the text shows. */
function refusalOf(file: LinkFile): Refusal {
  const forms = linkForms(file);
  const name = linkName(file);
  const folders = file.path.split("/").slice(0, -1);
  if (!forms.some((form) => !form.includes("/"))) {
    const reason = partReason(name, "the name", "name");
    const other = name.endsWith("]") ? "name ends with ]" : "a line break in the name";
    return { reason: reason ?? other, cause: "name" };
  }
  // The name reads well and names another file, so the path is needed, and it is a folder's fault if it fails.
  for (const folder of folders) {
    const reason = partReason(folder, "a folder's name", "a folder's name");
    if (reason) return { reason, cause: "folder" };
  }
  return { reason: "Serat could not confirm the link", cause: "unconfirmed" };
}

/** The bar before an alias; in a table's row it would end the cell unless escaped. */
const bar = (inTable: boolean): string => (inTable ? "\\|" : "|");

/**
 * What goes between the brackets of a link to `file`, or why nothing is written. `reaches` says whether a form
 * names this file in the index; without it only the text is checked. An alias that would break the link is left out.
 */
export function writeLink(
  file: LinkFile,
  place: { alias?: string; inTable?: boolean } = {},
  reaches: (form: string) => boolean = () => true,
): { inner: string } | { refused: Refusal } {
  const form = linkForms(file).find(reaches);
  if (form === undefined) return { refused: refusalOf(file) };
  const { alias, inTable = false } = place;
  if (alias === undefined || (inTable && alias.includes("|"))) return { inner: form };
  const inner = `${form}${bar(inTable)}${alias}`;
  const read = readLink(inner);
  const whole = closeOfLink(`${inner}]]`, 0) === inner.length && !/[\r\n]/.test(inner);
  return { inner: whole && read.note === form && read.display !== null ? inner : form };
}

/** The whole link: an image or a PDF is embedded. */
export function linkMarkup(inner: string, file: LinkFile): string {
  return !file.note && EMBEDDED.test(file.path) ? `![[${inner}]]` : `[[${inner}]]`;
}

/** Why a heading cannot follow a `#`; null when it can. */
export function headingRefusal(heading: string): Refusal | null {
  if (heading.startsWith("^")) return { reason: "heading starts with ^", cause: "heading" };
  const sign = firstSign(heading, ["#", "|", "[", "]]"]);
  if (sign) return { reason: `${sign} in the heading`, cause: "heading" };
  return heading.endsWith("]") ? { reason: "heading ends with ]", cause: "heading" } : null;
}
