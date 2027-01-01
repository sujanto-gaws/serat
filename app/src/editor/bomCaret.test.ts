// A note with a byte order mark (#428, #425; FR-EDT-01, FR-EDT-02, NFR-CMP-02, NFR-REL-01). The editor keeps
// the mark as the first character of line 0 (ADR-0016 §1), so these keep it first in the file and keep the
// Markdown behind it drawn as Markdown. `it.fails`: each shows a fault of today (#425). Make it `it` with the fix.

import {
  copyLineDown,
  copyLineUp,
  cursorCharLeft,
  cursorDocStart,
  cursorLineBoundaryBackward,
  deleteCharBackward,
  deleteCharForward,
  deleteLine,
  deleteLineBoundaryBackward,
  indentLess,
  indentMore,
  isolateHistory,
  insertNewlineAndIndent,
  moveLineDown,
  moveLineUp,
  redo,
  selectAll,
  selectDocStart,
  selectLineBoundaryBackward,
  splitLine,
  toggleBlockComment,
  transposeChars,
  undo,
} from "@codemirror/commands";
import { Annotation, StateEffect, type Transaction } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import { frontmatterEndLine } from "@/editor/reveal";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import type { Patch } from "@/ipc/generated/Patch";
import { textFromString } from "@/editor/patches";

if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () =>
    ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 0, 0);
}

const BOM = "\uFEFF";
const NOTE = `${BOM}# Title\n\nbody\n`;

/** Unmounted after each test: an editor left mounted keeps its save clocks running into the tests behind it. */
const mounted: { unmount(): void }[] = [];
afterEach(() => {
  for (const wrapper of mounted.splice(0)) wrapper.unmount();
  document.body.innerHTML = "";
});

type Api = {
  loadNote(t: string, p: string, h: string): Promise<boolean>;
  insertAtCursor(t: string): boolean;
  triggerSave(): Promise<unknown>;
};

async function open(text: string, more: Partial<EditorIpcAdapter> = {}) {
  let external: (c: ExternalChange) => void = () => undefined;
  const ipc: EditorIpcAdapter = {
    noteOpened: vi.fn().mockResolvedValue(undefined),
    noteClosed: vi.fn().mockResolvedValue(undefined),
    savePatch: vi.fn().mockResolvedValue({ path: "a.md", hash: "h9", mtime_ms: 0, bytes: 0 }),
    requestExternalDiff: vi.fn().mockResolvedValue(null),
    rebaseBuffer: vi.fn().mockResolvedValue([]),
    readFile: vi.fn(),
    writeFile: vi.fn(),
    onExternalChange: vi.fn(async (h: (c: ExternalChange) => void) => {
      external = h;
      return () => undefined;
    }),
    onClosing: vi.fn().mockResolvedValue(() => undefined),
    onClosingCancelled: vi.fn().mockResolvedValue(() => undefined),
    flushAck: vi.fn().mockResolvedValue(undefined),
    ...more,
  };
  const wrapper = mount(CodeMirrorEditor, { props: { ipc }, attachTo: document.body });
  mounted.push(wrapper);
  const api = wrapper.vm as unknown as Api;
  await api.loadNote(text, "a.md", "h0");
  const host = wrapper.find(".cm-editor-host").element as HTMLElement;
  const view = EditorView.findFromDOM(host.shadowRoot!.querySelector(".cm-content") as HTMLElement)!;
  /** The patches of the one save there has been. */
  const saved = async (): Promise<Patch[]> => {
    await api.triggerSave();
    return vi.mocked(ipc.savePatch).mock.calls[0]?.[0].patches ?? [];
  };
  const fromDisk = async (base: string, hash: string, edits: Patch[]) => {
    external({ kind: "changed", vault_id: "v", path: "a.md", base_hash: base, new_hash: hash, edits, whole: false });
    await flushPromises();
  };
  return { wrapper, view, api, ipc, saved, fromDisk };
}
const load = async (text: string): Promise<EditorView> => (await open(text)).view;
const patch = (line: number, col: number, toLine: number, toCol: number, insert: string): Patch => ({
  from: { line, col },
  to: { line: toLine, col: toCol },
  insert,
});
const paste = (view: EditorView, text: string) => {
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", { value: { getData: () => text, types: ["text/plain"] } });
  view.contentDOM.dispatchEvent(event);
};
/** What typing does: the selection is replaced. */
const type = (view: EditorView, text: string) => view.dispatch({ ...view.state.replaceSelection(text), userEvent: "input.type" });
const doc = (view: EditorView) => view.state.doc.toString();

describe("#428: the mark stays first in the file", () => {
  it("when the user types in a note just opened", async () => {
    const view = await load(NOTE);
    type(view, "Z");
    expect(doc(view).startsWith(BOM)).toBe(true);
  });

  it("when the user types at the start of the note (Ctrl+Home)", async () => {
    const view = await load(NOTE);
    view.dispatch({ selection: { anchor: view.state.doc.length } });
    cursorDocStart(view);
    type(view, "Z");
    expect(doc(view).startsWith(BOM)).toBe(true);
  });

  it("when the user selects all and types", async () => {
    const view = await load(NOTE);
    selectAll(view);
    type(view, "Z");
    expect(doc(view).startsWith(BOM)).toBe(true);
  });

  it("when the user deletes forward at the start", async () => {
    const view = await load(NOTE);
    deleteCharForward(view);
    expect(doc(view).startsWith(BOM)).toBe(true);
  });

  it("when the user presses Home, then Enter", async () => {
    const view = await load(NOTE);
    view.dispatch({ selection: { anchor: 5 } });
    cursorLineBoundaryBackward(view);
    insertNewlineAndIndent(view);
    expect(doc(view).startsWith(BOM)).toBe(true);
  });
});

/** The note is `\uFEFF` and then `rest`, with no second mark anywhere. */
const expectMarkFirst = (view: EditorView, rest: string) => expect(doc(view)).toBe(BOM + rest);
const at = (view: EditorView, anchor: number, head = anchor) => view.dispatch({ selection: { anchor, head } });

describe("#428: every way of changing the start of the note", () => {
  it.each([
    ["paste at the start", (v: EditorView) => paste(v, "new "), "new # Title\n\nbody\n"],
    ["select all, paste", (v: EditorView) => (selectAll(v), paste(v, "new")), "new"],
    ["select all, delete", (v: EditorView) => (selectAll(v), deleteCharForward(v)), ""],
    ["Backspace at the start", (v: EditorView) => deleteCharBackward(v), "# Title\n\nbody\n"],
    ["delete to the line's start", (v: EditorView) => (at(v, 4), deleteLineBoundaryBackward(v)), "itle\n\nbody\n"],
    ["a drop at the very start", (v: EditorView) => v.dispatch({ changes: { from: 0, insert: "drop " }, userEvent: "input.drop" }), "drop # Title\n\nbody\n"],
    ["a change from the start that names no user", (v: EditorView) => v.dispatch({ changes: { from: 0, to: 3, insert: "##" } }), "##Title\n\nbody\n"],
    ["indent the first line", (v: EditorView) => indentMore(v), "  # Title\n\nbody\n"],
    ["comment the first line", (v: EditorView) => (at(v, 1, 8), toggleBlockComment(v)), "<!-- # Title -->\n\nbody\n"],
    ["split the line", (v: EditorView) => splitLine(v), "\n# Title\n\nbody\n"],
    ["delete the first line", (v: EditorView) => deleteLine(v), "\nbody\n"],
    ["move the first line down", (v: EditorView) => moveLineDown(v), "\n# Title\nbody\n"],
    ["move the second line up", (v: EditorView) => (at(v, 9), moveLineUp(v)), "\n# Title\nbody\n"],
    ["copy the first line down", (v: EditorView) => copyLineDown(v), "# Title\n# Title\n\nbody\n"],
    ["copy the first line up", (v: EditorView) => copyLineUp(v), "# Title\n# Title\n\nbody\n"],
  ])("%s", async (_, act, rest) => {
    const view = await load(NOTE);
    act(view);
    expectMarkFirst(view, rest);
  });

  it.each([
    ["typing", (v: EditorView) => type(v, "Z"), 2],
    ["move the first line down", (v: EditorView) => (at(v, 3), moveLineDown(v)), 4],
    ["move the second line up", (v: EditorView) => (at(v, 9), moveLineUp(v)), 1],
    ["move a later line up onto the first", (v: EditorView) => (at(v, 12), moveLineUp(v), moveLineUp(v)), 3],
    ["indent the first line", (v: EditorView) => (at(v, 3), indentMore(v)), 5],
  ])("%s leaves the caret by the same text", async (_, act, head) => {
    const view = await load(NOTE);
    act(view);
    expect(view.state.selection.main.head).toBe(head);
  });

  it("Insert link puts the link after the mark", async () => {
    const h = await open(NOTE);
    expect(h.api.insertAtCursor("[[b]]")).toBe(true);
    expectMarkFirst(h.view, "[[b]]# Title\n\nbody\n");
  });

  it("the start of the note is one stop: nothing puts the caret before the mark", async () => {
    const view = await load(NOTE);
    expect(view.state.selection.main.head).toBe(1);
    for (const move of [cursorCharLeft, cursorDocStart, cursorLineBoundaryBackward]) {
      move(view);
      expect(view.state.selection.main.head, move.name).toBe(1);
    }
    at(view, 4);
    for (const select of [selectDocStart, selectLineBoundaryBackward]) {
      select(view);
      expect([view.state.selection.main.anchor, view.state.selection.main.head]).toEqual([4, 1]);
    }
    selectAll(view);
    expect(view.state.selection.main.from).toBe(1);
  });

  it("a note that holds only the mark: one stop, and what is typed comes after it", async () => {
    const view = await load(BOM);
    expect(view.state.selection.main.head).toBe(1);
    deleteCharBackward(view);
    deleteCharForward(view);
    cursorCharLeft(view);
    expect([doc(view), view.state.selection.main.head]).toEqual([BOM, 1]);
    type(view, "Z");
    expectMarkFirst(view, "Z");
  });

  it("a line copied whole does not carry the mark to where it is pasted", async () => {
    const view = await load(NOTE);
    // What CodeMirror puts on the clipboard for a whole line goes through these (jsdom has no selection to copy).
    const filters = view.state.facet(EditorView.clipboardOutputFilter);
    const out = (text: string) => filters.reduce((t, filter) => filter(t, view.state), text);
    expect(out(view.state.doc.line(1).text)).toBe("# Title");
    expect(out("body")).toBe("body");
  });

  it("undo and redo keep it", async () => {
    const view = await load(NOTE);
    selectAll(view);
    type(view, "Z");
    indentMore(view);
    undo(view);
    expectMarkFirst(view, "Z");
    undo(view);
    expectMarkFirst(view, "# Title\n\nbody\n");
    redo(view);
    expectMarkFirst(view, "Z");
  });

  it.each([
    ["typing at the start", (v: EditorView) => type(v, "Z"), [patch(0, 1, 0, 1, "Z")]],
    ["indent", (v: EditorView) => indentMore(v), [patch(0, 1, 0, 1, "  ")]],
    ["delete the first line", (v: EditorView) => deleteLine(v), [patch(0, 1, 1, 0, "")]],
    ["select all, type", (v: EditorView) => (selectAll(v), type(v, "Z")), [patch(0, 1, 3, 0, "Z")]],
  ])("%s: the saved patch does not touch the mark's bytes", async (_, act, patches) => {
    const h = await open(NOTE);
    act(h.view);
    expect(await h.saved()).toEqual(patches);
  });

  it("a note without a mark saves as before", async () => {
    const h = await open("# Title\n\nbody\n");
    type(h.view, "Z");
    expect(h.view.state.selection.main.head).toBe(1);
    expect(await h.saved()).toEqual([patch(0, 0, 0, 0, "Z")]);
  });

  it("Backspace at the start changes nothing and saves nothing", async () => {
    const h = await open(NOTE);
    deleteCharBackward(h.view);
    expect(await h.saved()).toEqual([]);
    expect(h.ipc.savePatch).not.toHaveBeenCalled();
  });

  it("a mark added on disk arrives, and the caret is behind it", async () => {
    const h = await open("body\n");
    await h.fromDisk("h0", "h1", [patch(0, 0, 0, 0, BOM)]);
    expectMarkFirst(h.view, "body\n");
    expect(h.view.state.selection.main.head).toBe(1);
    type(h.view, "Z");
    expect(await h.saved()).toEqual([patch(0, 1, 0, 1, "Z")]);
  });

  it("a mark removed on disk goes, and is not put back", async () => {
    const h = await open(NOTE);
    await h.fromDisk("h0", "h1", [patch(0, 0, 0, 1, "")]);
    expect(doc(h.view)).toBe("# Title\n\nbody\n");
    cursorDocStart(h.view);
    type(h.view, "Z");
    expect(await h.saved()).toEqual([patch(0, 0, 0, 0, "Z")]);
  });

  it("a mark added on disk between an undo and its redo stays first", async () => {
    const h = await open("body\n");
    type(h.view, "Z");
    undo(h.view);
    await h.fromDisk("h0", "h1", [patch(0, 0, 0, 0, BOM)]);
    redo(h.view);
    expect(doc(h.view).indexOf(BOM)).toBe(0);
  });

  it("a mark added on disk, then undo of what was typed before it", async () => {
    const h = await open("body\n");
    type(h.view, "Z");
    await h.saved();
    await h.fromDisk("h9", "h1", [patch(0, 0, 0, 0, BOM)]);
    undo(h.view);
    expectMarkFirst(h.view, "body\n");
  });

  it.each([
    ["adds", "body\n", BOM + "theirs\n"],
    ["removes", BOM + "body\n", "theirs\n"],
  ])("Take theirs %s the mark as the disk has it, and undo puts the typed text back", async (_, mine, theirs) => {
    const start = mine.startsWith(BOM) ? 1 : 0;
    const change = [patch(0, 0, 0, mine.length - 1, theirs.slice(0, -1))];
    const h = await open(mine, { savePatch: vi.fn().mockRejectedValue({ kind: "stale_hash", current_hash: "h2" }) });
    h.view.dispatch({ changes: { from: start, insert: "typed " } });
    await h.fromDisk("h0", "h2", change);
    await h.wrapper.find('[data-testid="take-theirs"]').trigger("click");
    await flushPromises();
    expect(doc(h.view)).toBe(theirs);
    undo(h.view);
    expect(doc(h.view)).toBe(mine.slice(0, start) + "typed " + mine.slice(start));
  });
});

// The review of the first round: a mark that is text stays text, a second mark never lands beside the note's own,
// and the ways an edit can reach the start of the note that the first round did not cover.
describe("#428: other marks, and other ways to the start", () => {
  const MID = `${BOM}a\nb\nc${BOM}d\n`;

  it.each([
    ["copy down a line with a mark inside", MID, (v: EditorView) => (at(v, 6), copyLineDown(v)), `a\nb\nc${BOM}d\nc${BOM}d\n`],
    ["copy up a line with a mark inside", MID, (v: EditorView) => (at(v, 6), copyLineUp(v)), `a\nb\nc${BOM}d\nc${BOM}d\n`],
    ["move down a line onto one with a mark inside", MID, (v: EditorView) => (at(v, 4), moveLineDown(v)), `a\nc${BOM}d\nb\n`],
    ["move up a line with a mark inside", MID, (v: EditorView) => (at(v, 6), moveLineUp(v)), `a\nc${BOM}d\nb\n`],
    ["move the first line down, a mark inside it", `${BOM}a${BOM}b\nc`, (v: EditorView) => moveLineDown(v), `c\na${BOM}b`],
    ["move the second line up, marks inside both", `${BOM}a${BOM}b\nc${BOM}`, (v: EditorView) => (at(v, 6), moveLineUp(v)), `c${BOM}\na${BOM}b`],
    ["select all, paste text that has a mark", NOTE, (v: EditorView) => (selectAll(v), paste(v, `${BOM}new`)), "new"],
    ["paste text that has a mark at the start", NOTE, (v: EditorView) => paste(v, `${BOM}new `), "new # Title\n\nbody\n"],
    ["drop text that has a mark at the start", NOTE, (v: EditorView) => v.dispatch({ changes: { from: 0, insert: `${BOM}new ` }, userEvent: "input.drop" }), "new # Title\n\nbody\n"],
    ["transpose at the start", `${BOM}one`, (v: EditorView) => transposeChars(v), "one"],
    ["transpose after the first character", `${BOM}one`, (v: EditorView) => (at(v, 2), transposeChars(v)), "noe"],
  ])("%s", async (_, text, act, rest) => {
    const view = await load(text);
    act(view);
    expectMarkFirst(view, rest);
  });

  it.each([
    ["outside the undo history, from a change on disk", false],
    ["by Take theirs", true],
  ])("undo never puts text before a mark that came %s", async (_, theirs) => {
    const h = await open("abc def\nx\n", theirs ? { savePatch: vi.fn().mockResolvedValueOnce({ path: "a.md", hash: "h9", mtime_ms: 0, bytes: 0 }).mockRejectedValue({ kind: "stale_hash", current_hash: "h2" }) } : {});
    h.view.dispatch({ changes: { from: 0, to: 4 }, userEvent: "delete" });
    await h.saved();
    if (theirs) {
      h.view.dispatch({ changes: { from: 0, to: 3, insert: "MINE" }, userEvent: "input", annotations: isolateHistory.of("full") });
      await h.fromDisk("h9", "h2", [patch(0, 0, 0, 3, `${BOM}DEF`)]);
      await h.wrapper.find('[data-testid="take-theirs"]').trigger("click");
      await flushPromises();
      expectMarkFirst(h.view, "DEF\nx\n");
      undo(h.view);
      expect(doc(h.view)).toBe("MINE\nx\n");
      undo(h.view);
      undo(h.view);
    } else {
      await h.fromDisk("h9", "h1", [patch(0, 0, 0, 3, `${BOM}DEF`)]);
      expectMarkFirst(h.view, "DEF\nx\n");
      undo(h.view);
      expectMarkFirst(h.view, "abc DEF\nx\n");
    }
    expect(doc(h.view).lastIndexOf(BOM)).toBeLessThan(1);
    redo(h.view);
    expect(doc(h.view).lastIndexOf(BOM)).toBeLessThan(1);
  });

  it.each([
    ["---", "---"],
    ["plain text", "title"],
    ["text indented by two", "  two"],
  ])("Enter after %s on line 1 indents as in a note without a mark", async (_, line) => {
    const made: string[] = [];
    for (const mark of ["", BOM]) {
      const view = await load(`${mark}${line}\nz`);
      at(view, mark.length + line.length);
      insertNewlineAndIndent(view);
      type(view, "new: 1");
      made.push(doc(view).slice(mark.length));
      document.body.innerHTML = "";
    }
    expect(made[1]).toBe(made[0]);
  });

  it.each(["    four", "  two", " one", "none"])("outdent %j on line 1 as in a note without a mark", async (line) => {
    const made: string[] = [];
    for (const mark of ["", BOM]) {
      const view = await load(`${mark}${line}\n  z`);
      at(view, mark.length + line.length);
      indentLess(view);
      made.push(doc(view).slice(mark.length));
      expect(doc(view).startsWith(mark)).toBe(true);
      document.body.innerHTML = "";
    }
    expect(made[1]).toBe(made[0]);
  });

  it("outdent over several lines from the first", async () => {
    const view = await load(`${BOM}    a\n    b\n`);
    selectAll(view);
    indentLess(view);
    expectMarkFirst(view, "  a\n  b\n");
  });

  // At the very start the change is rewritten, so that the mark stays first; right after the mark it is not.
  it.each([0, 1])("a change at %i keeps its annotations, and its effects keep their places", async (from) => {
    const view = await load(NOTE);
    const tag = Annotation.define<string>();
    const here = StateEffect.define<number>({ map: (pos, changes) => changes.mapPos(pos) });
    let seen: Transaction | undefined;
    view.dispatch({
      effects: StateEffect.appendConfig.of(EditorView.updateListener.of((u) => (seen = u.transactions.find((t) => t.docChanged) ?? seen))),
    });
    // The mark stays before what is inserted, so what follows the insertion does not move.
    view.dispatch({ changes: { from, insert: "ab" }, annotations: [tag.of("kept"), isolateHistory.of("full")], effects: here.of(5), userEvent: "input" });
    expect(seen?.annotation(tag)).toBe("kept");
    expect(seen?.annotation(isolateHistory)).toBe("full");
    expect(seen?.effects.find((e) => e.is(here))?.value).toBe(5);
    expect(doc(view).startsWith(`${BOM}ab# Title`)).toBe(true);
  });
});

describe("#425: what the parser reads as properties is drawn as properties", () => {
  const end = (text: string) => frontmatterEndLine(textFromString(text));

  it("behind a byte order mark", () => {
    expect(end(`${BOM}---\ntitle: x\n---\nbody\n`)).toBe(3);
  });

  it("longer than 200 lines", () => {
    const keys = Array.from({ length: 230 }, (_, i) => `k${i}: v\n`).join("");
    expect(end(`---\n${keys}---\nbody\n`)).toBe(232);
  });

  it("when the second line is ---, which closes nothing", () => {
    expect(end("---\n---\nkey: v\n---\nbody\n")).toBe(4);
  });

  it("in the editor itself: a comment in them is no heading, and their --- no rule", async () => {
    const view = await load(`${BOM}---\n# comment\nkey: v\n---\n\nbody`);
    view.dispatch({ selection: { anchor: view.state.doc.length } });
    const lines = [...view.contentDOM.querySelectorAll(".cm-line")].slice(0, 4);
    expect(lines.map((l) => l.className)).toEqual(Array(4).fill("cm-line serat-frontmatter"));
    expect(lines[1]!.textContent).toBe("# comment");
  });
});

describe("#425: a heading on the first line behind a byte order mark", () => {
  const first = async (text: string) => {
    const view = await load(text);
    view.dispatch({ selection: { anchor: view.state.doc.length } });
    return () => view.contentDOM.querySelector(".cm-line")!;
  };

  it.each([
    ["# Title", "serat-h1", "Title"],
    ["### Title ###", "serat-h3", "Title "],
    ["  ## *Title*", "serat-h2", "  Title"],
  ])("%j is drawn as it is without the mark", async (line, cls, text) => {
    const line1 = await first(`${BOM}${line}\n\nbody`);
    expect(line1().classList).toContain(cls);
    expect(line1().textContent!.replace(BOM, "")).toBe(text);
    const plain = await first(`${line}\n\nbody`);
    expect(plain().textContent).toBe(text);
  });

  it("a --- right after it is a rule, not its underline", async () => {
    const line1 = await first(`${BOM}# Title\n---\nbody`);
    expect(line1().className).toBe("cm-line serat-h1");
  });

  it.each(["#tag", "####### seven", "text # no"])("%j is no heading", async (line) => {
    const line1 = await first(`${BOM}${line}\n\nbody`);
    expect(line1().className).toBe("cm-line");
  });
});
