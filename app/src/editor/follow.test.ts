// The gestures of editor.md, "Following a link" (#439; FR-EDT-02, FR-EDT-03, FR-NAV-04, NFR-USE-01), on the
// editor's text, on the links drawn in table and callout widgets and in the split preview. jsdom lays nothing
// out, so where the pointer is comes from the event's element; real pointer positions are Playwright's.

import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import CodeMirrorEditor from "@/editor/CodeMirrorEditor.vue";
import { CommandRegistry } from "@/editor/commands";
import { ARRIVAL_MS, wikiTooltip } from "@/editor/follow";
import Preview from "@/editor/Preview.vue";
import type { EditorIpcAdapter } from "@/ipc/editorAdapter";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";

const NOTE = [
  "start",
  "see [[Alpha]] and [[Nobody]]",
  "",
  "| a | b |",
  "|---|---|",
  "| [[Alpha\\|shown]] | [[Nobody]] |",
  "",
  "> [!note] About [[Alpha]]",
  "> body [[Alpha#Risks]] here",
  "",
  "end",
].join("\n");

const linkIpc = {
  resolveLinks: vi.fn(async ({ targets }: { targets: string[] }) =>
    targets.map((target) => ({ target, path: target.startsWith("Alpha") ? "notes/Alpha.md" : null, subpath_found: target.includes("#") ? true : null, via: "index" as const })),
  ),
  onIndexChanged: async () => () => undefined,
  noteAnchors: vi.fn(),
  switcherQuery: vi.fn(),
} as unknown as LinkIpcAdapter;
const ipc = new Proxy({}, { get: () => async () => () => undefined }) as unknown as EditorIpcAdapter;

Range.prototype.getClientRects = () => [] as unknown as DOMRectList;

let wrapper: ReturnType<typeof mountEditor>;
function mountEditor(livePreview = true) {
  return mount(CodeMirrorEditor, { attachTo: document.body, props: { ipc, linkIpc, livePreview } });
}
const api = () => wrapper.vm as unknown as { loadNote(t: string, p: string, h: string): Promise<boolean>; getView(): any; getText(): string; arrive(a: number, b: number, s: string): void };
const view = () => api().getView();
const followed = () => (wrapper.emitted("follow-link") ?? []).map((e) => (e as any)[0].target);
const settle = async () => {
  for (let i = 0; i < 4; i += 1) await flushPromises();
};

async function open(livePreview = true): Promise<void> {
  wrapper = mountEditor(livePreview);
  await api().loadNote(NOTE, "src.md", "h0");
  await settle();
}

const inText = (text: string): Element =>
  [...view().contentDOM.querySelectorAll(".cm-line .serat-wikilink")].find((el) => (el as Element).textContent?.replace(/[\[\]]/g, "") === text) as Element;
const inWidget = (selector: string): HTMLAnchorElement => view().contentDOM.querySelector(`${selector} a`) as HTMLAnchorElement;

function mouse(el: Element, type: string, init: MouseEventInit = {}): MouseEvent {
  const event = new MouseEvent(type, { bubbles: true, composed: true, cancelable: true, button: 0, detail: 1, ...init });
  el.dispatchEvent(event);
  return event;
}

/** Press and release, and for an anchor the click the browser makes of them. */
async function click(el: Element, init: MouseEventInit = {}): Promise<void> {
  mouse(el, "mousedown", init);
  mouse(el, "mouseup", init);
  if (el.tagName === "A") mouse(el, "click", init);
  await settle();
}

beforeEach(() => open());
afterEach(() => {
  wrapper.unmount();
  document.body.innerHTML = "";
});

describe("a link in the editor's text", () => {
  it("drawn: a click opens it, and the caret does not move", async () => {
    await click(inText("Alpha"));
    expect(followed()).toEqual(["Alpha"]);
    expect(view().state.selection.main.head).toBe(0);
  });

  it("raw: a click is text, and Ctrl+click opens", async () => {
    view().dispatch({ selection: { anchor: NOTE.indexOf("see") } });
    await click(inText("Alpha"));
    expect(followed()).toEqual([]);
    await click(inText("Alpha"), { ctrlKey: true });
    expect(followed()).toEqual(["Alpha"]);
  });

  it("source mode shows raw text only: Ctrl+click opens, a click does not", async () => {
    wrapper.unmount();
    await open(false);
    await click(inText("Alpha"));
    expect(followed()).toEqual([]);
    await click(inText("Alpha"), { ctrlKey: true });
    expect(followed()).toEqual(["Alpha"]);
  });

  it("Shift, Alt, the middle and the right button never open", async () => {
    for (const init of [{ shiftKey: true }, { altKey: true }, { button: 1 }, { button: 2 }]) await click(inText("Alpha"), init);
    expect(followed()).toEqual([]);
  });

  it("a press that moves more than 4px selects from the press point and opens nothing", async () => {
    const link = inText("Alpha");
    mouse(link, "mousedown", { clientX: 0 });
    mouse(link, "mousemove", { clientX: 3, buttons: 1 });
    expect(view().hasFocus).toBe(false);
    mouse(link, "mousemove", { clientX: 40, buttons: 1 });
    mouse(link, "mouseup", { clientX: 40 });
    await settle();
    expect(followed()).toEqual([]);
    expect(view().hasFocus).toBe(true);
  });

  it("the second click of a double click does nothing", async () => {
    await click(inText("Alpha"));
    const selection = view().state.selection;
    const second = mouse(view().contentDOM.querySelector(".cm-line"), "mousedown", { detail: 2 });
    expect(second.defaultPrevented).toBe(true);
    expect(view().state.selection.eq(selection)).toBe(true);
    await settle();
    expect(followed()).toEqual(["Alpha"]);
  });

  it("a link to nothing is not opened: the caret lands in it and it is said", async () => {
    await click(inText("Nobody"));
    expect((wrapper.emitted("follow-link") as any[])[0][0].path).toBeNull();
    const at = view().state.selection.main.head;
    expect(view().state.doc.lineAt(at).number).toBe(2);
  });

  it("its tooltip is its path; a raw one says how to open it", async () => {
    mouse(inText("Alpha"), "mouseover");
    await settle();
    expect(view().dom.title).toBe("notes/Alpha.md");
    expect(view().dom.getAttribute("data-serat-link")).toBe("open");
    mouse(view().contentDOM.querySelector(".cm-line"), "mouseover");
    expect(view().dom.hasAttribute("title")).toBe(false);
    view().dispatch({ selection: { anchor: NOTE.indexOf("see") } });
    mouse(inText("Alpha"), "mouseover");
    await settle();
    expect(view().dom.title).toBe("notes/Alpha.md\nCtrl+click to open");
    expect(view().dom.getAttribute("data-serat-link")).toBe("text");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Control", ctrlKey: true }));
    expect(view().dom.getAttribute("data-serat-link")).toBe("open");
    window.dispatchEvent(new Event("blur"));
    expect(view().dom.getAttribute("data-serat-link")).toBe("text");
  });

  it("the tooltip's words, with untrusted text escaped", () => {
    const answer = (path: string | null, subpath_found: boolean | null) => ({ target: "", path, subpath_found, via: "index" as const });
    expect(wikiTooltip("Alpha#Risks", answer("p/Alpha.md", true))).toBe("p/Alpha.md \u203A Risks");
    expect(wikiTooltip("Alpha#Risks", answer("p/Alpha.md", false))).toBe("p/Alpha.md has no heading \u201CRisks\u201D");
    expect(wikiTooltip("Alpha#^abc", answer("p/Alpha.md", false))).toBe("p/Alpha.md has no block \u201C^abc\u201D");
    expect(wikiTooltip("Alpha", answer(null, null))).toBe("No note named \u201CAlpha\u201D");
    expect(wikiTooltip("a\u202Eb", answer(null, null))).not.toContain("\u202E");
  });

  it("the arrival mark stands for 1.5 s, or until something is typed", async () => {
    vi.useFakeTimers();
    try {
      const marked = () => view().contentDOM.querySelectorAll(".serat-arrival").length;
      api().arrive(0, 0, "x");
      expect(marked()).toBe(1);
      vi.advanceTimersByTime(ARRIVAL_MS);
      expect(marked()).toBe(0);
      api().arrive(0, 0, "x");
      view().dispatch({ changes: { from: 0, insert: "y" } });
      expect(marked()).toBe(0);
      expect(api().getText()).toBe(`y${NOTE}`);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("a link drawn in a widget", () => {
  it("table cells and callouts show the link's text, not its brackets", () => {
    expect(inWidget("td").textContent).toBe("shown");
    expect(inWidget(".serat-callout-title").textContent).toBe("Alpha");
    expect(inWidget(".serat-callout-body").textContent).toBe("Alpha#Risks");
    expect(api().getText()).toBe(NOTE);
  });

  it.each(["td", ".serat-callout-title", ".serat-callout-body"])("%s: a click opens it and reveals nothing", async (where) => {
    await click(inWidget(where));
    expect(followed()).toHaveLength(1);
    expect(followed()[0].startsWith("Alpha")).toBe(true);
    expect(view().state.selection.main.head).toBe(0);
  });

  it("Enter on a focused link is a click with no press", async () => {
    mouse(inWidget("td"), "click", { detail: 0 });
    await settle();
    expect(followed()).toHaveLength(1);
  });

  it("Shift, Alt, the second click and the middle button open nothing, and nothing navigates", async () => {
    for (const init of [{ shiftKey: true }, { altKey: true }, { detail: 2 }]) {
      expect(mouse(inWidget("td") ?? document.body, "click", init).defaultPrevented).toBe(true);
    }
    expect(mouse(inWidget("td"), "auxclick", { button: 1 }).defaultPrevented).toBe(true);
    await settle();
    expect(followed()).toEqual([]);
  });

  it("a link to nothing reads as one, and a click puts the caret in its source", async () => {
    const link = view().contentDOM.querySelectorAll("td a")[1] as HTMLAnchorElement;
    expect(link.classList.contains("serat-widget-missing")).toBe(true);
    await click(link);
    const at = view().state.selection.main.head;
    expect(view().state.doc.lineAt(at).text).toContain("[[Nobody]]");
    expect(view().contentDOM.querySelector("table")).toBeNull();
  });
});

describe("a wikilink in the split preview", () => {
  const preview = async () => {
    vi.useFakeTimers();
    const w = mount(Preview, { attachTo: document.body, props: { source: "[[Alpha]]", debounceMs: 0 } });
    await vi.waitFor(() => expect(w.element.querySelector("a")).not.toBeNull());
    vi.useRealTimers();
    return { w, a: w.element.querySelector("a") as HTMLAnchorElement };
  };

  it("opens on a click and on Ctrl+click; not with Shift or Alt, after a drag, or twice", async () => {
    const { w, a } = await preview();
    for (const init of [{ shiftKey: true }, { altKey: true }, { detail: 2 }, { button: 1 }]) mouse(a, "click", init);
    mouse(a, "mousedown", { clientX: 0 });
    mouse(a, "click", { clientX: 30 });
    expect(w.emitted("wikilink-click")).toBeUndefined();
    await click(a);
    await click(a, { ctrlKey: true });
    expect(w.emitted("wikilink-click")).toEqual([["Alpha"], ["Alpha"]]);
    expect(a.draggable).toBe(false);
    w.unmount();
  });
});

describe("web and email links (#440; FR-EDT-02)", () => {
  const WEB = [
    "start",
    "[t](https://a.example/1) <https://a.example/2> www.a.example/3",
    "",
    "| a |",
    "|---|",
    "| [cell](https://a.example/4) https://a.example/5 [n](note.md) `https://a.example/code` |",
    "",
    "end",
  ].join("\n");
  const addresses = () => (wrapper.emitted("external-link-click") ?? []).map((e) => (e as string[])[0]);

  beforeEach(async () => {
    await api().loadNote(WEB, "web.md", "h1");
    await settle();
  });

  it("bare and <..> addresses are drawn as links, and follow the same rule", async () => {
    const bare = [...view().contentDOM.querySelectorAll(".serat-bare-link")].map((e) => (e as Element).textContent);
    expect(bare).toEqual(["https://a.example/2", "www.a.example/3"]);
    for (const el of view().contentDOM.querySelectorAll(".serat-md-link, .serat-bare-link")) {
      if ((el as Element).textContent) await click(el as Element);
    }
    expect(addresses()).toEqual(["https://a.example/1", "https://a.example/2", "www.a.example/3"]);
    expect(view().state.selection.main.head).toBe(0);
  });

  it("in a table cell: links with no real address in the page, a note link by its label and code as code", async () => {
    const cell = view().contentDOM.querySelector("td") as HTMLElement;
    const links = [...cell.querySelectorAll("a")];
    expect(links.map((a) => a.textContent)).toEqual(["cell", "https://a.example/5", "n"]);
    expect(links.every((a) => a.getAttribute("href") === "#")).toBe(true);
    expect(links[0].title).toBe("Opens in your browser: https://a.example/4");
    expect(cell.textContent).not.toContain("note.md"); // v1.35
    await click(links[0]);
    expect(addresses()).toEqual(["https://a.example/4"]);
  });

  it("a focused widget link shows its address until it loses the keyboard", () => {
    const a = view().contentDOM.querySelector("td a") as HTMLAnchorElement;
    a.matches = () => true; // jsdom has no :focus-visible
    a.dispatchEvent(new FocusEvent("focus"));
    a.dispatchEvent(new FocusEvent("blur"));
    expect(wrapper.emitted("link-focus")).toEqual([["https://a.example/4"], [null]]);
  });

  it("in the preview: the tooltip is the address over the note's own title, and a refused scheme is reported", async () => {
    const w = mount(Preview, {
      attachTo: document.body,
      props: { source: '[a](https://a.example/ "https://good.example") [b](obsidian://x)', debounceMs: 0 },
    });
    await vi.waitFor(() => expect(w.element.querySelectorAll("a")).toHaveLength(2));
    const [a, b] = [...w.element.querySelectorAll("a")] as HTMLAnchorElement[];
    expect(a.title).toBe("Opens in your browser: https://a.example/");
    await click(a);
    await click(b);
    expect(w.emitted("external-link-click")).toEqual([["https://a.example/"], ["refused:"]]);
    w.unmount();
  });
});

describe("an aliased link in a table (`\\|`, read by the rule of #414)", () => {
  const TABLE = "start\n\n| a | b |\n|---|---|\n| [[Alpha\\|the alpha]] | [[Alpha#Risks\\|r]] |\n\nend";

  beforeEach(async () => {
    await api().loadNote(TABLE, "table.md", "h2");
    await settle();
  });

  it("drawn: the name is the alias and the target has no backslash", async () => {
    const links = () => [...view().contentDOM.querySelectorAll("td a")] as HTMLAnchorElement[];
    expect(links().map((a) => a.textContent)).toEqual(["the alpha", "r"]);
    expect(links().map((a) => a.title)).toEqual(["notes/Alpha.md", "notes/Alpha.md \u203A Risks"]);
    for (const at of [0, 1]) await click(links()[at]);
    expect(followed()).toEqual(["Alpha", "Alpha#Risks"]);
  });

  it("raw row: the same targets", async () => {
    view().dispatch({ selection: { anchor: TABLE.indexOf("[[") } });
    await settle();
    expect(view().contentDOM.querySelector("table")).toBeNull();
    const raw = [...view().contentDOM.querySelectorAll(".cm-line .serat-wikilink")] as Element[];
    for (const el of [raw[0], raw[raw.length - 1]]) await click(el, { ctrlKey: true });
    expect(followed()).toEqual(["Alpha", "Alpha#Risks"]);
  });
});

it("a widget link to nothing or to a missing heading says so before it is pointed at", async () => {
  linkIpc.resolveLinks = vi.fn(async ({ targets }: { targets: string[] }) =>
    targets.map((target) => ({ target, path: target.startsWith("Alpha") ? "notes/Alpha.md" : null, subpath_found: target.includes("#") ? false : null, via: "index" as const })),
  ) as never;
  await api().loadNote("x\n\n| a | b |\n|---|---|\n| [[Nobody]] | [[Alpha#Gone]] |\n", "said.md", "h3");
  await settle();
  expect([...view().contentDOM.querySelectorAll("td a")].map((a) => (a as HTMLElement).title)).toEqual([
    "No note named \u201CNobody\u201D",
    "notes/Alpha.md has no heading \u201CGone\u201D",
  ]);
});

describe("the split preview (round 2)", () => {
  const rendered = async (props: Record<string, unknown>) => {
    const w = mount(Preview, { attachTo: document.body, props: { debounceMs: 0, ...props } as never });
    await vi.waitFor(() => expect(w.element.querySelector("p, a")).not.toBeNull());
    return w;
  };

  it("a Markdown link to a note, or to a place in this one, is handed on as a link with no scheme", async () => {
    const w = await rendered({ source: "[n](Other.md) [h](#part) [s](obsidian://x)" });
    for (const a of w.element.querySelectorAll("a")) await click(a);
    expect(w.emitted("external-link-click")).toEqual([["#"], ["#"], ["refused:"]]);
    w.unmount();
  });

  it("forgets a place it did not find, so that later typing scrolls nothing", async () => {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = scrolled;
    try {
      const w = await rendered({ source: "text", place: { subpath: "Risks" } });
      await w.setProps({ source: "text\n\n## Risks" });
      await vi.waitFor(() => expect(w.element.querySelector("h2")).not.toBeNull());
      expect(scrolled).not.toHaveBeenCalled();
      // Another note's place is looked for in that note, not in what still stands in the pane.
      await w.setProps({ source: "## Other\n\nnew", place: { subpath: "Other" } });
      await vi.waitFor(() => expect(scrolled).toHaveBeenCalledTimes(1));
      w.unmount();
    } finally {
      delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });
});

it("during a composition a press is left alone and follows nothing; the next click opens", async () => {
  Object.defineProperty(view(), "compositionStarted", { get: () => true, configurable: true });
  // In the editor's text the press is CodeMirror's own, as on any text; a widget link must not hold it back.
  const press = mouse(inWidget("td"), "mousedown");
  mouse(inText("Alpha"), "mousedown");
  mouse(inText("Alpha"), "mouseup");
  await click(inWidget("td"));
  expect(followed()).toEqual([]);
  expect(press.defaultPrevented).toBe(false);
  delete (view() as { compositionStarted?: boolean }).compositionStarted;
  await click(inWidget("td"));
  expect(followed()).toEqual(["Alpha"]);
});

it("the title of a link to nothing shows bidi characters as escapes", async () => {
  await api().loadNote("x\n[[a\u202Egpj]]\n", "bidi.md", "h4");
  await vi.waitFor(() => expect(view().contentDOM.querySelector(".serat-link-unresolved")).not.toBeNull());
  expect(view().contentDOM.querySelector(".serat-link-unresolved").closest("[title]").getAttribute("title")).toBe(
    "No note named \u201Ca\u27E8U+202E\u27E9gpj\u201D",
  );
});

it("the split preview looks for a heading in the new note, not in the old one that has it too", async () => {
  const found: Element[] = [];
  Element.prototype.scrollIntoView = function (this: Element) {
    found.push(this);
  };
  try {
    const w = mount(Preview, { attachTo: document.body, props: { debounceMs: 0, source: "## Same\n\nold" } as never });
    await vi.waitFor(() => expect(w.element.querySelector("h2")).not.toBeNull());
    const old = w.element.querySelector("h2");
    await w.setProps({ source: "new\n\n## Same", place: { subpath: "Same" } } as never);
    await vi.waitFor(() => expect(found).toHaveLength(1));
    expect(found[0]).not.toBe(old);
    expect(found[0].isConnected).toBe(true);
    w.unmount();
  } finally {
    delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
  }
});

it("a repeating key is forgotten on blur: the command run next, from the palette, follows", async () => {
  wrapper.unmount();
  const commands = new CommandRegistry();
  wrapper = mount(CodeMirrorEditor, { attachTo: document.body, props: { ipc, linkIpc, livePreview: true, commands } });
  await api().loadNote(NOTE, "src.md", "h5");
  view().dispatch({ selection: { anchor: NOTE.indexOf("[[Alpha") + 3 } });
  const run = async () => {
    await commands.execute("editor.follow-link", view());
    await settle();
  };
  view().contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", repeat: true, bubbles: true }));
  view().dispatch({ selection: { anchor: NOTE.indexOf("[[Alpha") + 3 } });
  await run();
  expect(followed()).toEqual([]);
  view().contentDOM.dispatchEvent(new FocusEvent("blur")); // the key came up in another window
  await run();
  expect(followed()).toEqual(["Alpha"]);
});

it("draws a table whose mail link has a domain outside the BMP", async () => {
  await api().loadNote("x\n\n| a |\n|---|\n| [write](mailto:a@\u{1F600}/x.com) |\n", "emoji.md", "h6");
  await settle();
  expect((view().contentDOM.querySelector("td a") as HTMLElement).title).toBe("Opens in your mail app\nTo: a@%F0%9F%98%80/x.com");
});

describe("a link whose label holds an address goes to its destination", () => {
  const NOTE = [
    "start",
    "[www.shown.example](https://dest.example/page)",
    "[see https://inner.example/x now](https://outer.example/)",
    "[see https://alone.example/ here]",
    "[*see www.a.example*](https://b.example/3)",
    "[~~a@x.example~~](https://b.example/4) [**<https://inner.example/y>**](https://b.example/5)",
    "[www.empty.example]()",
    "",
    "| a |",
    "|---|",
    "| [www.shown.example](https://dest.example/page) |",
    "| [see https://inner.example/x now](https://outer.example/) |",
    "| [see https://alone.example/ here] |",
  ].join("\n");
  const addresses = () => (wrapper.emitted("external-link-click") ?? []).map((e) => (e as string[])[0]);

  beforeEach(async () => {
    await api().loadNote(NOTE, "labels.md", "h7");
    await settle();
  });

  it("in the text, wherever in the label it is clicked", async () => {
    for (const part of ["www.shown", "inner.example/x", "alone.example", "www.a.example", "a@x.example", "inner.example/y", "www.empty"]) {
      const el = [...view().contentDOM.querySelectorAll(".cm-line .serat-url")].find((e) => (e as Element).textContent?.includes(part));
      await click(el as Element);
    }
    // Inside bold, italics or strikethrough too; and `[..]()` goes nowhere, as in the preview.
    expect(addresses()).toEqual([
      "https://dest.example/page",
      "https://outer.example/",
      "https://alone.example/",
      "https://b.example/3",
      "https://b.example/4",
      "https://b.example/5",
    ]);
  });

  it("in a table", async () => {
    const links = [...view().contentDOM.querySelectorAll("td a")] as HTMLAnchorElement[];
    expect(links.map((a) => a.textContent)).toEqual(["www.shown.example", "see https://inner.example/x now", "https://alone.example/"]);
    for (const a of links) await click(a);
    expect(addresses()).toEqual(["https://dest.example/page", "https://outer.example/", "https://alone.example/"]);
  });

  it("is drawn with its label, in a paragraph, a list and a heading (#457)", async () => {
    await api().loadNote("x\n\npara [www.shown.example](https://dest.example/page) end\n\n- [www.a.example](https://b.example/)\n\n## [www.h.example](https://c.example/)", "p.md", "h8");
    await settle();
    const lines = [...view().contentDOM.querySelectorAll(".cm-line")].map((l) => (l as Element).textContent);
    expect(lines).toContain("para www.shown.example end");
    expect(lines.filter((l) => l?.includes("dest.example") || l?.includes("b.example") || l?.includes("c.example"))).toEqual([]);
    expect(lines.some((l) => l?.endsWith("www.a.example"))).toBe(true);
    expect(lines.some((l) => l?.endsWith("www.h.example"))).toBe(true);
  });
});
