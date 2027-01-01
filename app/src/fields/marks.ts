// The marks on inline fields (#366; inline-fields.md, "Appearance"; FR-EDT-05, FR-STR-02, NFR-USE-02): the key is
// set in mono, bold and in ink where the note's type declares it, dotted underline where it does not, quiet where
// nothing is judged. Both modes, no character hidden, visible lines only.

import { syntaxTree } from "@codemirror/language";
import type { Range } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin, type DecorationSet, type ViewUpdate } from "@codemirror/view";

import { fieldHost, typesChanged } from "@/fields/registry";
import { fieldsIn, noteType } from "@/fields/scan";
import { escapeUntrusted } from "@/refused/refusedText";

const bracket = Decoration.mark({ class: "serat-marker serat-field-bracket" });
const plainKey = Decoration.mark({ class: "serat-field-key" });
const declaredKey = Decoration.mark({ class: "serat-field-key serat-field-declared" });

function marks(view: EditorView): DecorationSet {
  const { state } = view;
  const types = state.facet(fieldHost).types;
  const type = noteType(state.doc);
  const fields = type !== null && typeof types !== "string" ? types.get(type) : undefined;
  const declared = fields && new Set(fields.map((field) => field.name));
  const out: Range<Decoration>[] = [];
  for (const field of fieldsIn(state, view.visibleRanges)) {
    let mark = plainKey;
    if (declared && !field.onTask) {
      mark = declared.has(field.key)
        ? declaredKey
        : Decoration.mark({ class: "serat-field-key serat-field-undeclared", attributes: { title: `${field.key} is not a field of ${escapeUntrusted(type!)}` } });
    }
    out.push(mark.range(field.keyFrom, field.keyTo));
    if (field.brackets) out.push(bracket.range(field.brackets[0], field.brackets[0] + 1), bracket.range(field.brackets[1], field.brackets[1] + 1));
  }
  return Decoration.set(out, true);
}

const plugin = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = marks(view);
    }
    update(update: ViewUpdate): void {
      if (
        update.docChanged ||
        update.viewportChanged ||
        syntaxTree(update.startState) !== syntaxTree(update.state) ||
        update.transactions.some((tr) => tr.effects.some((effect) => effect.is(typesChanged)))
      ) {
        this.decorations = marks(update.view);
      }
    }
  },
  { decorations: (value) => value.decorations },
);

const theme = EditorView.baseTheme({
  ".serat-field-key, .serat-field-key *": { fontFamily: "var(--serat-font-mono)", fontWeight: "400", color: "var(--serat-text-secondary)" },
  ".serat-field-declared, .serat-field-declared *": { fontWeight: "600", color: "var(--serat-text-primary)" },
  ".serat-field-undeclared": { textDecorationLine: "underline", textDecorationStyle: "dotted", textDecorationColor: "var(--serat-text-secondary)" },
});

export const fieldMarks = [plugin, theme];
