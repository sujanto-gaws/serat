// Completion of field names from the note's declared type (#366; inline-fields.md, "Completion of field names";
// FR-EDT-05, US-10, NFR-USE-01). A second source of the `[[` popup. Nothing is inserted that was not asked for: a
// popup that typing opened takes neither Enter nor the arrows.

import {
  closeCompletion,
  currentCompletions,
  selectedCompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import { StateEffect, StateField, type EditorState, type Extension } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";

import { fieldHost } from "@/fields/registry";
import { closers, noFieldAt, noteType, onTask } from "@/fields/scan";
import type { TypeField } from "@/ipc/generated/TypeField";
import { escapeUntrusted } from "@/refused/refusedText";

export interface FieldCompletion extends Completion {
  seratField: { requested: boolean; inert: boolean };
}

const KEY_NAME = /^[A-Za-z_][A-Za-z0-9_-]*$/;
/** A name's place at a line's start, and directly after a bracket that is not `[[` or `\[`. */
const AT_LINE = /^[ \t]*(?:(?:[-*+]|\d+[.)])[ \t]+(?:\[.\][ \t]+)?)?([A-Za-z_][A-Za-z0-9_-]*)?$/;
const AT_BRACKET = /(?<![\\[])[[(]([A-Za-z_][A-Za-z0-9_-]*)?$/;
const TASK_FIELDS = ["due", "owner", "est"];

/** The word the person closed the popup on: typing does not open it there again. */
const dismiss = StateEffect.define<number>();
const dismissed = StateField.define<number | null>({
  create: () => null,
  update(value, tr) {
    let next = value === null || !tr.docChanged ? value : tr.changes.mapPos(value, -1);
    for (const effect of tr.effects) if (effect.is(dismiss)) next = effect.value;
    return next;
  },
});

export const fieldCompletionState: Extension = dismissed;

const KINDS: Record<TypeField["kind"], string> = { text: "text", number: "number", date: "date", boolean: "true/false" };
const kindOf = (field: TypeField): string => (field.list ? `list of ${KINDS[field.kind]}` : KINDS[field.kind]);

/** Inserts `name`, and `::` with what goes with it where the line has none. */
function insert(view: EditorView, name: string, from: number, to: number, opener: string | null): void {
  const line = view.state.doc.lineAt(from);
  const after = view.state.sliceDoc(to, line.to);
  if (after.startsWith("::")) {
    view.dispatch({ changes: { from, to, insert: name }, selection: { anchor: from + name.length }, userEvent: "input.complete" });
    return;
  }
  const needsCloser = opener !== null && !closers(line.text.slice(0, from - line.from) + name + after, () => false).has(from - line.from - 1);
  const closer = needsCloser ? (opener === "[" ? "]" : ")") : "";
  // A closer goes after the caret, so the blank before the caret is always written with it.
  const space = needsCloser || !after.startsWith(" ") ? " " : "";
  view.dispatch({
    changes: { from, to, insert: `${name}::${space}${closer}` },
    selection: { anchor: from + name.length + 3 },
    userEvent: "input.complete",
  });
}

/** The one row that says why there is nothing to offer. */
function inert(from: number, text: string, requested: boolean): CompletionResult {
  const row: FieldCompletion = { label: text, seratField: { requested, inert: true }, apply: (view) => void closeCompletion(view) };
  return { from, options: [row], filter: false };
}

export function fieldCompletionSource(context: CompletionContext): CompletionResult | null {
  const { state, pos, explicit } = context;
  if (context.view?.composing) return null;
  const line = state.doc.lineAt(pos);
  const before = line.text.slice(0, pos - line.from);
  if (/\[\[[^[\]]*$/.test(before)) return null; // the wikilink source's
  const bracket = AT_BRACKET.exec(before);
  const at = bracket ?? AT_LINE.exec(before);
  if (!at) return null;
  const word = at[1] ?? "";
  const from = pos - word.length;
  const rest = line.text.slice(pos - line.from);
  const tail = /^[A-Za-z0-9_-]*/.exec(rest)![0];
  const opener = bracket ? bracket[0][0]! : null;
  if (!explicit) {
    if (word.length < 2 || state.field(dismissed, false) === from) return null;
    // Nothing after it but blanks, or the closer.
    if (!(opener === "[" ? /^\]?[ \t]*$/ : opener === "(" ? /^\)?[ \t]*$/ : /^[ \t]*$/).test(rest)) return null;
  }
  if (noFieldAt(state, from)) return null;

  const types = state.facet(fieldHost).types;
  const name = noteType(state.doc);
  const no = (text: string) => (explicit ? inert(from, text, true) : null);
  if (types === "loading") return no("Reading types\u2026");
  if (types === "unready") return no("Field names appear when the index is ready.");
  if (name === null) return no("No type. Add type: to the properties to get field names.");
  const declared = types.get(name);
  if (!declared) {
    const near = [...types.keys()].find((other) => other.toLowerCase() === name.toLowerCase());
    const said = escapeUntrusted(name);
    return no(near ? `No type \u201C${said}\u201D. Did you mean \u201C${escapeUntrusted(near)}\u201D?` : `No type note declares \u201C${said}\u201D.`);
  }

  const task = onTask(state, from);
  // A name that cannot be an inline key is prose in the body.
  const fields = declared.filter((field) => KEY_NAME.test(field.name)).map((field) => ({ name: field.name, detail: `${kindOf(field)}${field.required ? ", required" : ""}`, kind: kindOf(field) }));
  if (task) {
    for (const field of fields) field.detail = `${field.kind}, goes to the task`;
    for (const extra of TASK_FIELDS) if (!fields.some((f) => f.name === extra)) fields.push({ name: extra, detail: "goes to the task", kind: "" });
  }
  if (fields.length === 0) return no(`${escapeUntrusted(name)} declares no fields for the body.`);
  // Typing opens it for a prefix in its own case only: a sentence starts `Status`, a field `status`.
  const matches = fields.filter((field) => (explicit ? field.name.toLowerCase().startsWith(word.toLowerCase()) : field.name.startsWith(word)));
  if (matches.length === 0) return no(`No field of ${escapeUntrusted(name)} starts with \u201C${word}\u201D.`);

  const section = { name: `${escapeUntrusted(name)} fields` };
  const options: FieldCompletion[] = matches.map((field, index) => ({
    label: field.name,
    detail: field.detail,
    section,
    boost: -index / 1000, // declared order
    sortText: String(index).padStart(5, "0"),
    seratField: { requested: explicit, inert: false },
    apply: (view, _completion, start, end) => insert(view, field.name, start, end, opener),
  }));
  return { from, to: pos + tail.length, options, filter: false };
}

/** The field row that `Enter`, `Tab` and the arrows would act on, if one is showing. */
export function fieldRow(state: EditorState): FieldCompletion["seratField"] | null {
  if (currentCompletions(state).length === 0) return null;
  return (selectedCompletion(state) as FieldCompletion | null)?.seratField ?? null;
}

/** Closes a popup that a key is not to act in: the self-opened one, and the row that inserts nothing. Returns
 * nothing: the key goes on to do what it does. */
export function leaveUnasked(view: EditorView): void {
  const row = fieldRow(view.state);
  if (row && (row.inert || !row.requested)) closeCompletion(view);
}

/** `Esc`: the popup does not come back by itself for the same word. */
export function dismissFieldPopup(view: EditorView): void {
  if (!fieldRow(view.state)) return;
  const head = view.state.selection.main.head;
  const line = view.state.doc.lineAt(head);
  const word = /[A-Za-z0-9_-]*$/.exec(line.text.slice(0, head - line.from))![0];
  view.dispatch({ effects: dismiss.of(head - word.length) });
}

/** The chip that says which key takes the highlighted row, where `Enter` would not (components.md §5). */
export function tabChip(completion: Completion): Node | null {
  const row = (completion as FieldCompletion).seratField;
  if (!row || row.requested || row.inert) return null;
  const chip = document.createElement("span");
  chip.className = "serat-tab-chip";
  chip.appendChild(document.createElement("kbd")).textContent = "Tab";
  const said = chip.appendChild(document.createElement("span"));
  said.className = "serat-sr-only";
  said.textContent = " to insert";
  return chip;
}
