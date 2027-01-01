// What happened between a choice and the index's answer (#436; ui/screens/editor.md, "When a line is shown: only
// for what the person did not do"). A link is written only when nothing did.

import { type Extension, StateField } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";

import { fromDisk } from "@/editor/byteOrderMark";

/** How often the person, and how often a merge from disk, has changed this editor state. */
const activity = StateField.define<{ life: object; person: number; outside: number }>({
  create: () => ({ life: {}, person: 0, outside: 0 }),
  update(value, tr) {
    if (tr.docChanged && tr.annotation(fromDisk)) return { ...value, outside: value.outside + 1 };
    const moved = tr.selection !== undefined && !tr.newSelection.eq(tr.startState.selection.map(tr.changes));
    return tr.docChanged || moved ? { ...value, person: value.person + 1 } : value;
  },
});

export const choiceActivity: Extension = activity;

export type Since = "nothing" | "moved on" | "outside";

/** `moved`: whether something besides the editor's text has changed, as another note or a cover. */
export function watchChoice(view: EditorView, moved: () => boolean): () => Since {
  const then = view.state.field(activity, false);
  // A safeguard: no state of the editor lacks the field, a note shown as plain text (#398) included. In one that did,
  // the text and the selection themselves would be compared, and a merge from disk would count as the person's own,
  // which writes nothing and says nothing.
  if (!then) {
    const { doc, selection } = view.state;
    return () => (view.state.readOnly || moved() || view.state.doc !== doc || !view.state.selection.eq(selection) ? "moved on" : "nothing");
  }
  return () => {
    const now = view.state.field(activity, false);
    if (view.state.readOnly || moved() || !now || now.life !== then.life || now.person !== then.person) return "moved on";
    return now.outside !== then.outside ? "outside" : "nothing";
  };
}
