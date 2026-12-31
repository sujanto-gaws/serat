// The words for what a note's type says is wrong with it (type-warnings.md "Wording" and "A value that can't be
// read"; #370, #379; FR-STR-01, FR-STR-05, US-09). Pure, so that the bar, and later the underlines' tooltips
// (inline-fields.md), say one fact one way. Nothing here reads the note: it words what the index answered.

import type { DeclaredKind } from "@/ipc/generated/DeclaredKind";
import type { NoteWarnings } from "@/ipc/generated/NoteWarnings";
import type { RefusalReason } from "@/ipc/generated/RefusalReason";
import type { TypeRegistry } from "@/ipc/generated/TypeRegistry";
import type { TypeWarning } from "@/ipc/generated/TypeWarning";
import { escapeUntrusted } from "@/refused/refusedText";

/** A run of a sentence; `mono` marks a form to type. */
export interface Segment {
  text: string;
  mono?: boolean;
}

/** One row: one field and kind, standing for `count` warnings. */
export interface WarningRow {
  key: string;
  field: string;
  count: number;
  short: string;
  sentence: Segment[];
  /** Set for an unreadable value of a declared field: its sentence says this, which the open list may say once. */
  unreadable?: { without: Segment[] };
}

export const VALUE_CUT = 40;
export const AS_LAST_SAVED = "(as last saved)";
export const TYPES_UPDATING = "Types are updating.";
export const NO_WARNINGS = "No type warnings.";
export const NO_DECLARED_TYPE = "This note has no declared type.";
export const NOT_CHECKED_YET = "This note hasn't been checked yet.";
export const NOT_CHECKED_NOT_READY = "This note hasn't been checked: the index is not ready.";
export const NOT_CHECKED_CHANGED = "This note hasn't been checked since its last change.";
export const CHECK_FAILED = "Serat couldn't check this note. Run Show type warnings to try again.";
export const TYPE_NOTE_NO_PROBLEMS = "This type note has no problems.";
/** A line about the saved note, said while the buffer has unsaved edits: the mark is part of the sentence. */
export const ofTheSaved = (line: string): string => `${line.slice(0, -1)} ${AS_LAST_SAVED}.`;
export const LEFT_OUT = "Queries leave it out and the note is unchanged.";
export const LEFT_OUT_ALL = "Queries leave out values that can't be read. The note is unchanged.";
const NO_TYPE = "Until it can, the note has no type and is not checked. The note is unchanged.";

function cut(value: string): string {
  const points = Array.from(value);
  return escapeUntrusted(points.length > VALUE_CUT ? `${points.slice(0, VALUE_CUT).join("")}\u2026` : value);
}

const quoted = (value: string): string => `\u201C${cut(value)}\u201D`;

/** `a`, `a or b`, `a, b or c`. */
function joined(items: string[], last: "and" | "or"): string {
  return items.length < 2 ? items.join("") : `${items.slice(0, -1).join(", ")} ${last} ${items[items.length - 1]}`;
}

/** The first three values, then how many are left. */
function listed(values: string[]): string {
  const shown = values.slice(0, 3).map(quoted);
  return values.length > 3 ? `${shown.join(", ")} and ${values.length - 3} more` : joined(shown, "and");
}

const NOT_A: Record<DeclaredKind, [string, string]> = {
  text: ["not text", "not text"],
  number: ["not a number", "not numbers"],
  date: ["not a date", "not dates"],
  boolean: ["not true or false", "not true or false"],
};

/** More than six: the first five, "or one of N others". */
function canBe(values: string[]): string {
  const shown = values.map(cut);
  return shown.length > 6
    ? `It can be ${shown.slice(0, 5).join(", ")} or one of ${shown.length - 5} others.`
    : `It can be ${joined(shown, "or")}.`;
}

const plain = (text: string): Segment => ({ text });
const form = (text: string): Segment => ({ text, mono: true });

const WHY: Record<RefusalReason, Segment[]> = {
  syntax: [plain("the line is written in a way Serat doesn't read")],
  unquoted_link: [plain("a link in a list has no quotes")],
  continued: [plain("it goes on past its line, or a bracket is left open")],
  block_text: [plain("it is a block of text, marked "), form("|"), plain(" or "), form(">")],
  quote: [plain("a quote never closes")],
  nested: [plain("it has a list or named values inside it, or uneven indentation")],
};

function whatToWrite(reason: RefusalReason, field: string): Segment[] {
  switch (reason) {
    case "syntax":
      return [plain("Write "), form(`${field}: value`), plain(" on one line, with a space after the colon and no quotes around "), form(field), plain(".")];
    case "unquoted_link":
      return [plain("Put each link in quotes: "), form('- "[[Ann]]"')];
    case "continued":
      return [
        plain("Put the whole value on the "),
        form(`${field}:`),
        plain(" line. For a list, leave nothing after the colon and put each item on its own line below. A bracket that is only text, as in "),
        form("[0, 5)"),
        plain(", needs quotes around the value."),
      ];
    case "block_text":
      return [plain("Put the text on the "), form(`${field}:`), plain(" line.")];
    case "quote":
      return [plain("Close the quote on the same line.")];
    case "nested":
      return [
        plain("Write one value, or a list of plain items, all indented alike. An item that is only text, such as "),
        form("a: b"),
        plain(" or "),
        form("[a]"),
        plain(", goes in quotes."),
      ];
  }
}

/** The values `field` of `type` may take; `null` if the registry did not say. */
function allowed(types: TypeRegistry | null, type: string | null, field: string): string[] | null {
  return types?.types.find((t) => t.name === type)?.fields.find((f) => f.name === field)?.values ?? null;
}

/** One row per field and kind, in the order the index returned them. */
export function warningRows(warnings: TypeWarning[], type: string | null, types: TypeRegistry | null): WarningRow[] {
  const groups = new Map<string, TypeWarning[]>();
  for (const warning of warnings) {
    const key = JSON.stringify([warning.kind, warning.kind === "type_case" ? warning.written : warning.field]);
    const group = groups.get(key);
    if (group) group.push(warning);
    else groups.set(key, [warning]);
  }
  return [...groups].map(([key, group]) => row(key, group, type, types));
}

function row(key: string, group: TypeWarning[], type: string | null, types: TypeRegistry | null): WarningRow {
  const first = group[0]!;
  if (first.kind === "type_case") {
    const text = `No type ${quoted(first.written)}. Did you mean ${quoted(first.declared)}?`;
    return { key, field: "type", count: group.length, short: text, sentence: [plain(text)] };
  }
  const field = escapeUntrusted(first.field);
  const of = (short: string, text: string): WarningRow => ({ key, field, count: group.length, short, sentence: [plain(text)] });
  switch (first.kind) {
    case "not_coercible": {
      const [one, many] = NOT_A[first.expected];
      const values = group.map((w) => (w.kind === "not_coercible" ? w.value : ""));
      return of(
        `${field} is ${one}`,
        values.length === 1
          ? `${field} is ${one}: ${quoted(first.value)}. It is kept as text.`
          : `${field} has ${values.length} values that are ${many}: ${listed(values)}.`,
      );
    }
    case "missing":
      return of(`${field} is missing`, `${field} is required and missing.`);
    case "not_in_values": {
      const values = group.map((w) => (w.kind === "not_in_values" ? w.value : ""));
      const list = allowed(types, type, first.field);
      const said =
        values.length === 1 ? `${field} is ${quoted(first.value)}.` : `${field} has ${values.length} values that are not listed: ${listed(values)}.`;
      // The registry can leave a type out (too large), or the request fail: then no list.
      const unlisted = values.length === 1 ? `${field} is ${quoted(first.value)}, which is not a listed value.` : said;
      return of(`${field} is not a listed value`, list ? `${said} ${canBe(list)}` : unlisted);
    }
    case "several_values":
      return of(
        `${field} has ${first.count} values`,
        `${field} has ${first.count} values, and ${type === null ? "its type" : escapeUntrusted(type)} allows one.`,
      );
    case "unreadable": {
      const head = [plain(`${field} in the properties can't be read: `), ...WHY[first.reason], plain(". ")];
      const write = whatToWrite(first.reason, field);
      const noType = first.field === "type";
      return {
        key,
        field,
        count: group.length,
        short: `${field} can't be read`,
        sentence: [...head, plain(`${noType ? NO_TYPE : LEFT_OUT} `), ...write],
        unreadable: noType ? undefined : { without: [...head, ...write] },
      };
    }
  }
}

/** What the bar says of one answer. */
export interface BarContent {
  /** The note's name; for a type note, its file name. */
  name: string;
  /** `null` for a note without a type, and for a type note. */
  type: string | null;
  heading: string;
  rows: WarningRow[];
  /** How many warnings there are, and how many of them the answer holds. */
  total: number;
  received: number;
  typeNote: boolean;
}

const article = (word: string): string => (/^[aeiou]/i.test(word) ? "an" : "a");

/** `null`: there is nothing to show. */
export function barContent(path: string, answer: NoteWarnings, types: TypeRegistry | null): BarContent | null {
  const file = escapeUntrusted(path.slice(path.lastIndexOf("/") + 1));
  if (answer.check.kind === "type_note") {
    const rows = answer.check.problems.map((problem, i) => {
      const text = escapeUntrusted(problem);
      return { key: `${i}`, field: "", count: 1, short: text, sentence: [plain(text)] };
    });
    return rows.length === 0
      ? null
      : { name: file, type: null, heading: `${file}, a type note`, rows, total: rows.length, received: rows.length, typeNote: true };
  }
  if (answer.total === 0) return null;
  const name = file.replace(/\.md$/i, "");
  const type = answer.type_name === null ? null : escapeUntrusted(answer.type_name);
  return {
    name,
    type,
    heading: type === null ? name : `${name}, ${article(type)} ${type} note`,
    rows: warningRows(answer.warnings, answer.type_name, types),
    total: answer.total,
    received: answer.warnings.length,
    typeNote: false,
  };
}

/** No warning received although there are some: very long names. */
export function notListed(total: number): string {
  return `${total} ${total === 1 ? "warning" : "warnings"}, not listed because a name is very long.`;
}

/** The warnings the first `shown` rows do not stand for. Every "more" counts warnings, never rows. */
export function moreThan(content: BarContent, shown: number): number {
  return content.total - content.rows.slice(0, shown).reduce((sum, r) => sum + r.count, 0);
}

const stop = (text: string): string => (/[.?!]$/.test(text) ? text : `${text}.`);

/** The live region's words: at most three short forms, then "and N more". */
export function spoken(content: BarContent): string {
  if (content.rows.length === 0) return `${content.name}: ${notListed(content.total)}`;
  const said = content.rows.slice(0, 3).map((r) => stop(r.short));
  const more = moreThan(content, 3);
  return `${content.name}: ${said.join(" ")}${more > 0 ? ` and ${more} more.` : ""}`;
}
