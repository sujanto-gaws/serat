// #398 (NFR-REL-01, FR-EDT-01; ADR-0016): what happens to the files when the Markdown parser throws.
//
// @lezer/markdown can overflow the stack on a few thousand nested `**` or `![..](u)`. Where it does depends on
// the engine's stack size, so these tests throw on a marker word instead: the real parser is wrapped, and throws
// the same RangeError from the same place (inline parsing). The cases at the end use real depth.
//
// Each marker scenario runs twice with the same steps and assertions: with a harmless word it must pass (which
// shows that the steps and assertions work), and with the marker it is an expected failure until #398 is fixed.
// When the fix lands those cases turn red: change `expectedFailure` to `it`.
//
// Which case turns red says less than its name. The fix to the load order alone (the old buffer stays when the
// load throws) turns all three "open another note" cases red, the marker, bold and callout ones, so a red bold
// case does not show that a parser depth guard exists. A parser guard alone does not fix the callout, whose
// throw is not the parser's.
//
// Not modelled here: the parser throwing in CodeMirror's background parse, below the first screen. In the app
// the next keystroke then throws as it does in the "typed" scenario.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Patch } from "@/ipc/generated/Patch";

const MARK = "BOOM398";
const CALM = "calm398";
/** Deep bold takes about 15 s on a loaded machine once the parser no longer throws. */
const DEADLINE_MS = 150_000;

const disk = new Map<string, string>();
let tree: ((m: unknown) => void) | null = null;

const hashOf = (text: string) => `h:${text}`;
const offsetOf = (text: string, at: { line: number; col: number }) =>
  text.split("\n").slice(0, at.line).reduce((n, line) => n + line.length + 1, 0) + at.col;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    const args = (raw.args ?? raw) as Record<string, unknown>;
    const path = args.path as string;
    switch (cmd) {
      case "read_file": {
        const text = disk.get(path)!;
        return Promise.resolve({ path, text, hash: hashOf(text) });
      }
      case "save_patch": {
        const before = disk.get(path)!;
        if (args.base_hash !== hashOf(before)) {
          return Promise.reject({ kind: "stale_hash", path, current_hash: hashOf(before) });
        }
        let text = before;
        for (const p of [...(args.patches as Patch[])].reverse()) {
          text = text.slice(0, offsetOf(before, p.from)) + p.insert + text.slice(offsetOf(before, p.to));
        }
        disk.set(path, text);
        return Promise.resolve({ path, hash: hashOf(text), mtime_ms: 1, bytes: text.length });
      }
      case "note_opened":
      case "note_closed":
        return Promise.resolve();
      case "open_tree": {
        const channel = raw.onMessage as { onmessage: (m: unknown) => void };
        tree = (m) => channel.onmessage(m);
        return Promise.resolve();
      }
      default:
        return new Promise(() => {});
    }
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));

vi.mock("@/editor/markdownLanguage", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/editor/markdownLanguage")>();
  const { Language, LanguageSupport } = await import("@codemirror/language");
  return {
    ...actual,
    seratMarkdown: () => {
      const { language } = actual.seratMarkdown();
      const parser = (language.parser as import("@lezer/markdown").MarkdownParser).configure({
        parseInline: [
          {
            name: "Throw398",
            before: "Escape",
            parse(cx, _next, pos) {
              if (pos === cx.offset && cx.slice(cx.offset, cx.end).includes("BOOM398")) {
                throw new RangeError("Maximum call stack size exceeded (stub, #398)");
              }
              return -1;
            },
          },
        ],
      });
      return new LanguageSupport(new Language(language.data, parser, [], "markdown"));
    },
  };
});

const { default: App } = await import("./App.vue");
const { default: CodeMirrorEditor } = await import("@/editor/CodeMirrorEditor.vue");

type View = import("@codemirror/view").EditorView;
type Editor = { getText(): string; getView(): View; triggerSave(): Promise<unknown> };

// jsdom has no text layout; CodeMirror's measuring frame asks for it.
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;

// The stub or the overflow can also surface from one of CodeMirror's timers, after the step that caused it.
// Those are the fault under test. Any other stray error is kept: it fails a control, and `expectedFailure`
// looks for it, because `it.fails` would take a failing hook for the failure it expects.
let strays: unknown[] = [];
const onError = (event: ErrorEvent) => {
  event.preventDefault();
  if (!String(event.error?.message).startsWith("Maximum call stack size exceeded")) strays.push(event.error);
};

let wrapper: VueWrapper;
const settle = async () => {
  for (let i = 0; i < 6; i += 1) await flushPromises();
};
const editor = () => wrapper.findComponent(CodeMirrorEditor).vm as unknown as Editor;
const save = async () => {
  await editor().triggerSave();
  await settle();
};

async function open(path: string): Promise<void> {
  tree?.({ kind: "listing", dir: "", entries: [...disk.keys()].map((name) => ({ name, kind: "note", sidecar: false })) });
  await settle();
  await wrapper.find(`[data-path="${path}"]`).trigger("click");
  await settle();
}

beforeEach(async () => {
  disk.clear();
  tree = null;
  // CodeMirror and Vue report the throw on the console; the assertions below are about the files.
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  strays = [];
  window.addEventListener("error", onError);
  window.__SERAT_BOOT__ = { vault: "/vault", vault_id: "v1", open: null, exit_after_ready: false } as never;
  wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  await settle();
});

afterEach(async () => {
  wrapper.unmount();
  await settle();
  window.removeEventListener("error", onError);
  vi.restoreAllMocks();
  expect(strays).toEqual([]);
});

/** An assertion about what is in the files: the only failure an expected failure is allowed to have. */
class FileAssertion extends Error {}
function aboutFiles(check: () => void): void {
  try {
    check();
  } catch (error) {
    throw new FileAssertion((error as Error).message);
  }
}

/** `it.fails` counts any failure as the expected one, a timeout included. So the scenario's error is rethrown
 * only if it is the file assertion; after anything else the body returns, and the case shows red. */
function expectedFailure(name: string, scenario: () => Promise<void>): void {
  // Above the deadline, so that Vitest's own timeout is never what ends the case.
  it.fails(name, async () => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error("deadline")), DEADLINE_MS);
    });
    try {
      await Promise.race([scenario(), late]);
    } catch (error) {
      if (error instanceof FileAssertion && strays.length === 0) throw error;
      process.stderr.write(`#398 "${name}" failed for another reason: ${String(error)} ${strays.join(" ")}\n`);
      strays = [];
    } finally {
      clearTimeout(timer);
    }
  }, DEADLINE_MS + 30_000);
}

/** Open a healthy note, then one the parser may throw on, then type into whatever is on screen. */
async function openAnotherAndType(second: string): Promise<void> {
  const first = "alpha note\n\nsecond line of alpha\n";
  disk.set("a.md", first);
  disk.set("b.md", second);
  await open("a.md");
  await open("b.md");

  const screen = editor().getText();
  const shown = screen === first ? "a.md" : "b.md";
  expect(screen).toBe(disk.get(shown));
  editor().getView().dispatch({ changes: { from: 0, insert: "ZZ" } });
  await save();

  // The typed text is in the note on screen, and no other file moved.
  aboutFiles(() => expect(Object.fromEntries(disk)).toEqual({ "a.md": first, "b.md": second, [shown]: `ZZ${screen}` }));
}

/** Native input, as a browser does it: the DOM changes first and CodeMirror reads it back. */
async function typeIntoLine(word: string): Promise<void> {
  disk.set("a.md", "alpha\n\nbravo\n");
  await open("a.md");

  const view = editor().getView();
  const line = view.contentDOM.querySelector(".cm-line")!;
  line.firstChild!.textContent = `alpha ${word}`;
  try {
    (view as unknown as { observer: { flush(): void } }).observer.flush();
  } catch {
    // In a browser this is an uncaught error from the observer's callback.
  }
  await save();

  const screen = [...view.contentDOM.querySelectorAll(".cm-line")].map((l) => l.textContent).join("\n");
  expect(screen).toContain(`alpha ${word}`);
  aboutFiles(() => expect(disk.get("a.md")).toBe(screen));
}

// A fix that refuses the paste and says so, instead of taking it, has to change the last assertion.
async function paste(word: string): Promise<void> {
  disk.set("a.md", "alpha\n\nbravo\n");
  await open("a.md");

  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", { value: { getData: () => `${word} ` } });
  editor().getView().contentDOM.dispatchEvent(event);
  await save();

  aboutFiles(() => expect(disk.get("a.md")).toBe(`${word} alpha\n\nbravo\n`));
}

const scenarios: Array<[string, (word: string) => Promise<void>]> = [
  ["keys typed after opening another note reach only the note on screen", (w) => openAnotherAndType(`bravo note ${w}\n`)],
  ["text typed on screen is saved", typeIntoLine],
  ["pasted text is saved", paste],
];

describe("#398: the parser throws (NFR-REL-01, FR-EDT-01)", () => {
  for (const [name, scenario] of scenarios) {
    it(`control, no throw: ${name}`, () => scenario(CALM));
    expectedFailure(name, () => scenario(MARK));
  }
});

describe("#398: real nesting depth", () => {
  // Far past the depth that overflows Node's default stack, so that neither sits near the limit.
  const bold = (n: number) => `${"**a ".repeat(n)}b${" a**".repeat(n)}\n`;
  // Not the parser: calloutFences (queryBlock.ts) recurses once per level while the block widgets are built.
  // The text before the callout keeps the caret out of it, so that it is drawn as a widget.
  const callout = (n: number) => `intro\n\n> [!note]\n> ${"- ".repeat(n)}x\n`;

  expectedFailure("keys typed after opening a deeply nested note reach only the note on screen", () => openAnotherAndType(bold(30_000)));
  it("control, shallow: a callout with nested list markers", () => openAnotherAndType(callout(10)));
  // 40,000: still overflows a worker thread's 4 MB stack, should the tests move to threads.
  expectedFailure("keys typed after opening a deeply nested callout reach only the note on screen", () => openAnotherAndType(callout(40_000)));
});
