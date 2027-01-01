// Field marks and completion of field names in the editor (#366; inline-fields.md; FR-EDT-05, FR-STR-02, US-10,
// NFR-USE-01).
import { completionStatus, currentCompletions, startCompletion } from "@codemirror/autocomplete";
import type { EditorView } from "@codemirror/view";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import type { TypeRegistry } from "@/ipc/generated/TypeRegistry";

const field = (name: string, extra: Partial<TypeRegistry["types"][0]["fields"][0]> = {}) => ({
  name, kind: "text" as const, list: false, required: false, values: null, default: null, ...extra,
});
const REGISTRY: TypeRegistry = {
  types: [{ name: "project", fields: [field("status", { required: true }), field("started", { kind: "date", list: true }), field("échéance")] }],
  truncated: false,
};
const HEAD = "---\ntype: project\n---\n\n";

let wrapper: VueWrapper;
let view: EditorView;

async function open(body: string, head = HEAD, registry?: () => Promise<unknown>): Promise<void> {
  const queryIpc = {
    query: vi.fn(() => new Promise<never>(() => {})),
    onIndexStatus: vi.fn(async () => () => undefined),
    typeRegistry: vi.fn((registry ?? (async () => ({ kind: "ready", value: REGISTRY }))) as () => Promise<any>),
  };
  wrapper = mount(CodeMirrorEditor, { attachTo: document.body, props: { queryIpc } });
  await flushPromises();
  view = (wrapper.element.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-content") as any).cmTile.root.view;
  const text = head + body;
  const caret = text.indexOf("‸");
  // A loaded note: a popup accepts nothing in a read-only editor.
  await (wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean> }).loadNote(text.replace("‸", ""), "a.md", "h0");
  view.dispatch({ selection: { anchor: caret < 0 ? 0 : caret } });
  await flushPromises();
}

const content = () => view.contentDOM;
const key = (name: string, extra: KeyboardEventInit = {}) => {
  const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...extra });
  content().dispatchEvent(event);
  return event;
};
const type = (text: string) => {
  const at = view.state.selection.main.head;
  view.dispatch({ changes: { from: at, insert: text }, selection: { anchor: at + text.length }, userEvent: "input.type" });
};
const settle = async () => {
  await new Promise((done) => setTimeout(done, 200));
  await flushPromises();
};
const labels = () => currentCompletions(view.state).map((c) => c.label);
const line = () => view.state.doc.lineAt(view.state.selection.main.head).text;
const caretLine = () => {
  const l = view.state.doc.lineAt(view.state.selection.main.head);
  const at = view.state.selection.main.head - l.from;
  return `${l.text.slice(0, at)}‸${l.text.slice(at)}`;
};
const marks = () => [...content().querySelectorAll(".serat-field-key")].map((el) => [el.textContent, el.className, el.getAttribute("title")]);

// jsdom has no layout, and CodeMirror measures text on a frame of its own.
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;
Range.prototype.getBoundingClientRect ??= () => new DOMRect();

afterEach(() => {
  wrapper.unmount();
  document.body.innerHTML = "";
});

describe("field marks", () => {
  it("say which keys the note's type declares; a task's field is not judged; no byte changes", async () => {
    const body = "status:: a\nstatsu:: b\n- [ ] ship [status:: c]\n`status:: d`\n";
    await open(body);
    expect(marks()).toEqual([
      ["status::", "serat-field-key serat-field-declared", null],
      ["statsu::", "serat-field-key serat-field-undeclared", "statsu is not a field of project"],
      ["status::", "serat-field-key", null],
    ]);
    expect([...content().querySelectorAll(".serat-field-bracket")].map((el) => el.textContent)).toEqual(["[", "]"]);
    expect(view.state.doc.toString()).toBe(HEAD + body);
  });

  it("follow the type as it is typed, and judge nothing without one", async () => {
    await open("status:: a", "---\ntype: projec‸\n---\n\n");
    expect(marks()).toEqual([["status::", "serat-field-key", null]]);
    type("t");
    expect(marks()[0]![1]).toBe("serat-field-key serat-field-declared");
  });
});

describe("field completion", () => {
  it("opens for two letters in the name's case, in declared order, and takes neither Enter nor the arrows", async () => {
    await open("s‸");
    type("t");
    await settle();
    expect(labels()).toEqual(["status", "started"]);
    key("Enter");
    expect(completionStatus(view.state)).toBeNull();
    expect(view.state.doc.toString()).toBe(`${HEAD}st\n`);

    type("st");
    await settle();
    expect(labels()).toEqual(["status", "started"]);
    key("ArrowUp");
    expect(completionStatus(view.state)).toBeNull();
    expect(view.state.doc.toString()).toBe(`${HEAD}st\nst`);
  });

  it("does not open for a sentence, after other text, in code, or in the properties", async () => {
    for (const [body, typed] of [["S‸", "t"], ["the s‸", "t"], ["```\ns‸\n```", "t"], ["`s‸`", "t"], ["[[s‸]]", "t"]] as const) {
      await open(body);
      type(typed);
      await settle();
      expect(labels().filter((l) => l === "status"), body).toEqual([]);
      wrapper.unmount();
    }
    await open("", "---\ntype: project\ns‸\n---\n");
    startCompletion(view);
    await settle();
    expect(labels()).toEqual([]);
  });

  it("Tab accepts the selected name with `::`, and is the webview's where nothing is open", async () => {
    await open("‸");
    type("st");
    await settle();
    expect((content().getRootNode() as ShadowRoot).querySelector(".serat-tab-chip")?.textContent).toBe("Tab to insert");
    const taken = key("Tab");
    expect(taken.defaultPrevented).toBe(true);
    expect(caretLine()).toBe("status:: ‸");
    const free = key("Tab");
    expect(free.defaultPrevented).toBe(false);
    expect(caretLine()).toBe("status:: ‸");
  });

  it("Tab is taken in the popup's first moments too, and accepts nothing yet", async () => {
    await open("‸");
    type("st");
    await vi.waitFor(() => expect(labels()).not.toEqual([]), { interval: 1 });
    expect(key("Tab").defaultPrevented).toBe(true);
    expect(line()).toBe("st");
  });

  it("asked for, takes any prefix without regard to case, and Enter inserts; a bracket is closed", async () => {
    await open("see [STA‸");
    startCompletion(view);
    await settle();
    expect(labels()).toEqual(["status", "started"]);
    expect((content().getRootNode() as ShadowRoot).querySelector(".serat-tab-chip")).toBeNull();
    key("ArrowDown");
    key("Enter");
    expect(caretLine()).toBe("see [started:: ‸]");
  });

  it("replaces a whole name before `::`, and keeps a closer that is there", async () => {
    await open("[st‸xx:: 1]");
    startCompletion(view);
    await settle();
    key("Enter");
    expect(caretLine()).toBe("[status‸:: 1]");
  });

  it("on a task says the field goes to the task, and adds the task's own three", async () => {
    await open("- [ ] ship [‸]");
    startCompletion(view);
    await settle();
    expect(currentCompletions(view.state).map((c) => [c.label, c.detail])).toEqual([
      ["status", "text, goes to the task"],
      ["started", "list of date, goes to the task"],
      ["due", "goes to the task"],
      ["owner", "goes to the task"],
      ["est", "goes to the task"],
    ]);
  });

  it("asked where there is nothing to offer, says why in one row that inserts nothing", async () => {
    for (const [body, head, said] of [
      ["‸", "", "No type. Add type: to the properties to get field names."],
      ["‸", "---\ntype: Project\n---\n", "No type \u201CProject\u201D. Did you mean \u201Cproject\u201D?"],
      ["zz‸", HEAD, "No field of project starts with \u201Czz\u201D."],
    ] as const) {
      await open(body, head);
      startCompletion(view);
      await settle();
      expect(labels()).toEqual([said]);
      const before = view.state.doc.toString();
      key("Enter");
      expect(view.state.doc.toString().length).toBe(before.length + 1);
      wrapper.unmount();
    }
    await open("‸");
  });

  it("asked for while the types are being read, the list takes the row's place when they arrive", async () => {
    let answer!: (value: unknown) => void;
    await open("‸", HEAD, () => new Promise((resolve) => (answer = resolve)));
    startCompletion(view);
    await settle();
    expect(labels()).toEqual(["Reading types\u2026"]);
    answer({ kind: "ready", value: REGISTRY });
    await settle();
    expect(labels()).toEqual(["status", "started"]);
  });

  it("after Esc stays closed for the same word", async () => {
    await open("‸");
    type("st");
    await settle();
    key("Escape");
    type("a");
    await settle();
    expect(labels()).toEqual([]);
    type("\nst");
    await settle();
    expect(labels()).not.toEqual([]);
  });

  it("the wikilink popup is the wikilink's inside a field's value", async () => {
    await open("owner:: ‸");
    type("[[st");
    await settle();
    expect(labels()).not.toContain("status");
  });
});
