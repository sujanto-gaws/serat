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
let status: Array<(status: unknown) => void> = [];

async function open(body: string, head = HEAD, registry?: () => Promise<unknown>, linkIpc?: unknown): Promise<void> {
  const queryIpc = {
    query: vi.fn(() => new Promise<never>(() => {})),
    onIndexStatus: vi.fn(async () => () => undefined),
    typeRegistry: vi.fn((registry ?? (async () => ({ kind: "ready", value: REGISTRY }))) as () => Promise<any>),
  };
  wrapper = mount(CodeMirrorEditor, { attachTo: document.body, props: { queryIpc, vaultId: "vA", ...(linkIpc ? { linkIpc } : {}) } as never });
  await flushPromises();
  view = (wrapper.element.querySelector(".cm-editor-host")!.shadowRoot!.querySelector(".cm-content") as any).cmTile.root.view;
  status = queryIpc.onIndexStatus.mock.calls.map((call) => (call as unknown[])[0] as (s: unknown) => void);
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
const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
/** Past the typing delay and the popup's first moments; on a loaded machine, until nothing is still being asked. */
const settle = async () => {
  await sleep(200);
  if (completionStatus(view.state) === "pending") {
    await vi.waitFor(() => expect(completionStatus(view.state)).not.toBe("pending"), { timeout: 10_000 });
    await sleep(100);
  }
  await flushPromises();
};
// Several editors are mounted in a case: the default limit is short for that on a busy machine.
vi.setConfig({ testTimeout: 30_000 });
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

  it("with a blank after the caret the closer still goes after it, so the value lands inside", async () => {
    for (const [body, asked, wanted] of [
      ["see (st‸ and more", true, "see (status:: ‸) and more"],
      ["see (‸ ", false, "see (status:: ‸) "],
    ] as const) {
      await open(body);
      if (asked) startCompletion(view);
      else type("st");
      await settle();
      key("Tab");
      expect(caretLine()).toBe(wanted);
      wrapper.unmount();
    }
    await open("‸");
  });

  it("asked for at the end of an open block offers nothing", async () => {
    for (const body of ["```js\n‸", "~~~\n‸", "<!--\n‸", "<div>\n‸", "> ```\n> ‸"]) {
      await open(body);
      startCompletion(view);
      await settle();
      expect(labels(), body).toEqual([]);
      wrapper.unmount();
    }
    for (const body of ["```\n```\n‸", "<div>\n\n‸", "<pre></pre>\n‸"]) {
      await open(body);
      startCompletion(view);
      await settle();
      expect(labels(), body).toContain("status");
      wrapper.unmount();
    }
    await open("‸");
  });

  it("names a type with its bidi controls shown, in a row and in a mark's title", async () => {
    await open("‸", "---\ntype: a\u202Eb\n---\n");
    startCompletion(view);
    await settle();
    expect(labels()[0]).not.toContain("\u202E");
    expect(labels()[0]).toContain("202E");
    wrapper.unmount();
    const odd = "p\u202Eq";
    await open("statsu:: x\n‸", `---\ntype: ${odd}\n---\n`, async () => ({ kind: "ready", value: { types: [{ name: odd, fields: [field("status")] }], truncated: false } }));
    const title = content().querySelector(".serat-field-undeclared")!.getAttribute("title")!;
    expect(title).not.toContain("\u202E");
    expect(title).toContain("202E");
  });

  it("Tab on a link that cannot be written says why and writes nothing", async () => {
    const linkIpc = {
      resolveLinks: async ({ targets }: { targets: string[] }) => targets.map((target) => ({ target, path: "a#b.md", subpath_found: null, via: "index" })),
      switcherQuery: async ({ seq }: { seq: number }) => ({ seq, discarded: false, corpus: "index", items: [{ path: "a#b.md", link_text: "a#b", candidate: "a#b", matched: "name", title: null }] }),
      noteAnchors: vi.fn(),
      onIndexChanged: async () => () => undefined,
      onIndexStatus: async () => () => undefined,
    };
    await open("see [[‸", HEAD, undefined, linkIpc);
    type("a#".slice(0, 1) + "b");
    await settle();
    const row = (content().getRootNode() as ShadowRoot).querySelector(".cm-tooltip-autocomplete li")!;
    expect(row.className).toContain("serat-completion-refused");
    const before = view.state.doc.toString();
    expect(key("Tab").defaultPrevented).toBe(true);
    expect(view.state.doc.toString()).toBe(before);
    expect(completionStatus(view.state)).toBeNull();
    expect(wrapper.emitted("say")?.flat().join()).toContain("a#b");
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

describe("the types are one vault's", () => {
  const other: TypeRegistry = { types: [{ name: "project", fields: [field("state")] }], truncated: false };
  const ready = (value: TypeRegistry) => ({ kind: "ready" as const, value });

  it("after a switch nothing of the old vault's is marked or offered, until the new one has answered", async () => {
    const waits: Array<(value: unknown) => void> = [];
    let first = true;
    await open("status:: x\nst‸", HEAD, () => {
      if (first) {
        first = false;
        return Promise.resolve(ready(REGISTRY));
      }
      return new Promise((resolve) => waits.push(resolve));
    });
    expect(marks()[0]![1]).toBe("serat-field-key serat-field-declared");
    startCompletion(view);
    await settle();
    expect(labels()).toEqual(["status", "started"]);

    await wrapper.setProps({ vaultId: "vB" } as never);
    expect(completionStatus(view.state)).toBeNull();
    expect(marks()[0]![1]).toBe("serat-field-key");
    startCompletion(view);
    await settle();
    expect(labels()).toEqual(["Reading types\u2026"]);
    expect(waits).toHaveLength(1);
    waits[0]!(ready(other));
    await settle();
    expect(marks()[0]![1]).toBe("serat-field-key serat-field-undeclared");
  });

  it("an answer the old vault gives late is dropped, and the new one is asked all the same", async () => {
    const waits: Array<(value: unknown) => void> = [];
    await open("status:: x\n‸", HEAD, () => new Promise((resolve) => waits.push(resolve)));
    const old = waits.length;
    await wrapper.setProps({ vaultId: "vB" } as never);
    expect(waits.length).toBe(old + 1); // not held up by what the old vault still owes
    waits[old]!(ready(other));
    await flushPromises();
    for (const answer of waits.slice(0, old)) answer(ready(REGISTRY));
    await flushPromises();
    expect(marks()[0]![1]).toBe("serat-field-key serat-field-undeclared");
  });

  it("the new vault's index becoming ready is asked about, whatever the old one's last state", async () => {
    let answer: unknown = ready(REGISTRY);
    await open("‸", HEAD, async () => answer);
    const say = () => status.forEach((listener) => listener({ vault_id: "vA", state: { kind: "ready", note_count: 1 } }));
    say();
    await flushPromises();
    answer = { kind: "not_ready", state: { kind: "opening" } };
    await wrapper.setProps({ vaultId: "vB" } as never);
    await flushPromises();
    answer = ready(other);
    say();
    await flushPromises();
    startCompletion(view);
    await settle();
    expect(labels()).toEqual(["state"]);
  });
});
