// Tasks #454 and #456 (NFR-REL-01, C-04; ADR-0008): replies out of order. A write's reply that arrives after the
// difference answering the next write leaves a conflict with edits against a base that has moved; a difference that
// arrives after the file already equals the base is no conflict at all. The disk is kept here and patched by each
// save, so that it can be held against the screen.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { offsetAt, posAt, textFromString } from "@/editor/patches";
import { minimalReplacement } from "@/editor/reconcile";
import { deferred, harness, written } from "@/editor/switchHarness";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import type { FileWritten } from "@/ipc/generated/FileWritten";
import type { Patch } from "@/ipc/generated/Patch";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

/** What turns `from` into `to`, as serat-app answers it. */
function patches(from: string, to: string): Patch[] {
  const change = minimalReplacement(from, to);
  const text = textFromString(from);
  return change.from === change.to && !change.insert
    ? []
    : [{ from: posAt(text, change.from), to: posAt(text, change.to), insert: change.insert }];
}

const difference = (from: string, base_hash: string, to: string, new_hash: string): ExternalChange => ({
  kind: "changed",
  vault_id: "vA",
  path: "a.md",
  base_hash,
  new_hash,
  edits: patches(from, to),
  whole: false,
});

/** A file of one note, with the hash of each text it has had. */
function file(text: string, hash: string) {
  const disk = { text, hash };
  let saves = 0;
  return {
    disk,
    set(text: string, hash: string) {
      Object.assign(disk, { text, hash });
    },
    readFile: vi.fn(async () => ({ path: "a.md", text: disk.text, hash: disk.hash, mtime_ms: 0, bytes: 0 })),
    savePatch: vi.fn(async (args: { base_hash: string; patches: Patch[] }) => {
      if (args.base_hash !== disk.hash) throw { kind: "stale_hash", path: "a.md", current_hash: disk.hash };
      const base = textFromString(disk.text);
      let out = "";
      let at = 0;
      for (const p of args.patches) {
        out += disk.text.slice(at, offsetAt(base, p.from)) + p.insert;
        at = offsetAt(base, p.to);
      }
      Object.assign(disk, { text: out + disk.text.slice(at), hash: `s${(saves += 1)}` });
      return written(disk.hash);
    }),
    rebaseBuffer: vi.fn(async (args: { buffer: string }) => patches(disk.text, args.buffer)),
  };
}

const LOADED = "one\ntwo\nend";
const WRITTEN = "X\none\ntwo\nend";
/** Changed once more by someone else after the recreation, so that the conflict is real. */
const THEIRS = "Y\nX\none\ntwo\nend";

/** A deleted note saved twice: the second write is refused as stale and its difference is answered first, then the
 * first write's reply moves the base to the text it wrote. */
async function lateReply(theirs = THEIRS, hash = "h2") {
  const first = deferred<FileWritten>();
  const f = file(theirs, hash);
  const diff = vi.fn().mockResolvedValueOnce(difference(LOADED, "h0", theirs, hash));
  const h = harness({
    writeFile: vi
      .fn()
      .mockReturnValueOnce(first.promise)
      .mockRejectedValue({ kind: "stale_hash", path: "a.md", current_hash: hash }),
    requestExternalDiff: diff,
    readFile: f.readFile,
    savePatch: f.savePatch,
    rebaseBuffer: f.rebaseBuffer,
  });
  await h.open(LOADED);
  h.type("X\n", 0);
  await h.external({ kind: "deleted", path: "a.md", vault_id: "vA" });
  const save = () => (h.wrapper.vm as unknown as { triggerSave(): Promise<unknown> }).triggerSave();
  void save();
  void save();
  await vi.advanceTimersByTimeAsync(0);
  first.resolve(written("h1"));
  await vi.advanceTimersByTimeAsync(0);
  return { h, f, diff };
}

const card = (h: ReturnType<typeof harness>) => h.wrapper.find('[data-testid="external-conflict"]').exists();

describe("edits answered for a base that has moved since (#454)", () => {
  it("*Keep mine*: the next save makes the disk what the screen shows", async () => {
    const { h, f } = await lateReply();
    await h.click("keep-mine");
    h.type("!", 5);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.api.getText()).toBe("X\none!\ntwo\nend");
    expect(f.disk.text).toBe(h.api.getText());
  });

  it("*Take theirs* takes the disk's text", async () => {
    const { h } = await lateReply();
    await h.click("take-theirs");
    expect(h.api.getText()).toBe(THEIRS);
  });

  it("*Compare* shows the disk's text when the difference cannot be asked for again", async () => {
    const { h, diff } = await lateReply();
    diff.mockRejectedValue({ kind: "io", path: "a.md", message: "x" });
    await h.click("compare");
    expect(h.wrapper.findAll('[data-testid="compare-disk"] .ln').map((l) => l.text())).toEqual(THEIRS.split("\n"));
  });
});

describe("a conflict whose new hash is the base is none (#456)", () => {
  it("a late reply that moves the base to the conflict's hash closes it", async () => {
    const { h, f } = await lateReply(WRITTEN, "h1");
    expect(card(h)).toBe(false);
    h.type("!", 5);
    await vi.advanceTimersByTimeAsync(1000);
    expect(f.disk.text).toBe(h.api.getText());
  });

  /** A conflict at "h1" with the save that will make the base "h1" still out: the text saved is theirs. */
  async function saving(autosave = true) {
    const slow = deferred<FileWritten>();
    const h = harness({ savePatch: vi.fn().mockReturnValueOnce(slow.promise).mockRejectedValue({ kind: "io" }) });
    await h.open("one");
    h.type("!");
    await h.external(difference("one", "h0", "two", "h1"));
    expect(card(h)).toBe(true);
    if (autosave) await vi.advanceTimersByTimeAsync(1000);
    return { h, slow };
  }

  it("a save that makes the base the conflict's hash closes it", async () => {
    const { h, slow } = await saving();
    slow.resolve(written("h1"));
    await vi.advanceTimersByTimeAsync(0);
    expect(card(h)).toBe(false);
  });

  it("the same when the save is the one made on leaving the note, and the next one fails", async () => {
    const { h, slow } = await saving(false);
    const loaded = h.api.loadNote("b", "b.md", "h0");
    h.type("?");
    slow.resolve(written("h1"));
    expect(await loaded).toBe(false);
    expect(card(h)).toBe(false);
  });

  it("a difference answered after *Take theirs* opens no second conflict, and the disk stays what is shown", async () => {
    const slow = deferred<ExternalChange>();
    const f = file("two", "h1");
    const h = harness({
      requestExternalDiff: vi.fn().mockReturnValueOnce(slow.promise),
      readFile: f.readFile,
      savePatch: f.savePatch,
      rebaseBuffer: f.rebaseBuffer,
    });
    await h.open("one");
    h.type("!");
    // 1. The save is refused and asks for the difference; the event brings it first, and *Take theirs* is pressed.
    await vi.advanceTimersByTimeAsync(1000);
    await h.external(difference("one", "h0", "two", "h1"));
    await h.click("take-theirs");
    expect(h.api.getText()).toBe("two");
    // 2. The slow answer arrives, made against the old base.
    slow.resolve(difference("one", "h0", "two", "h1"));
    await vi.advanceTimersByTimeAsync(0);
    expect(card(h)).toBe(false);
    // 3. Typed, saved while a choice (were there one) reads the file.
    h.type(" abc");
    const read = deferred<{ path: string; text: string; hash: string; mtime_ms: number; bytes: number }>();
    f.readFile.mockReturnValueOnce(read.promise);
    if (card(h)) await h.click("take-theirs");
    await vi.advanceTimersByTimeAsync(1000);
    read.resolve({ path: "a.md", text: "two", hash: "h1", mtime_ms: 0, bytes: 0 });
    await vi.advanceTimersByTimeAsync(0);
    // 4. The screen and the disk are the same, also after one more key and its save.
    expect(f.disk.text).toBe(h.api.getText());
    h.type("Z");
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.api.getText()).toBe("two abcZ");
    expect(f.disk.text).toBe(h.api.getText());
  });
});

const SENTENCE = "Serat could not read the file on disk. Nothing was changed.";
const failed = (h: ReturnType<typeof harness>) => h.wrapper.get('[data-testid="external-read-failed"]');

describe("a choice that cannot be carried out (#456, N1 and N2)", () => {
  /** A conflict with no edit script for the base, so that a choice reads the file. */
  async function reading() {
    const f = file("theirs", "h2");
    const diff = vi.fn().mockRejectedValue({ kind: "io", path: "a.md", message: "x" });
    const h = harness({ readFile: f.readFile, savePatch: f.savePatch, requestExternalDiff: diff, rebaseBuffer: f.rebaseBuffer });
    await h.open("one");
    h.type("!", 0);
    await h.external({
      ...difference("one", "h0", "theirs", "h2"),
      edits: [{ from: { line: 9, col: 0 }, to: { line: 9, col: 0 }, insert: "x" }],
    } as ExternalChange);
    return { h, f };
  }

  it.each(["keep-mine", "take-theirs"])("%s with a file that cannot be read says so, and the choice stays", async (button) => {
    const { h, f } = await reading();
    f.readFile.mockRejectedValueOnce({ kind: "io" });
    await h.click(button);
    expect(failed(h).text()).toBe(SENTENCE);
    expect(failed(h).attributes("role")).toBe("status");
    expect(h.api.getText()).toBe("!one");
    await h.click(button);
    expect(card(h)).toBe(false);
  });

  it("the line is in the card before it has words, and is written once for each press that fails", async () => {
    const { h, f } = await reading();
    const node = failed(h).element;
    expect(node.textContent).toBe("");
    const written: string[] = [];
    new MutationObserver(() => written.push(node.textContent!)).observe(node, { childList: true, characterData: true, subtree: true });
    for (let press = 0; press < 2; press += 1) {
      let refuse!: (e: unknown) => void;
      f.readFile.mockImplementationOnce(() => new Promise((_, reject) => (refuse = reject)));
      await h.click("take-theirs");
      expect(node.textContent).toBe(""); // gone at the press
      refuse({ kind: "io" });
      await vi.advanceTimersByTimeAsync(0);
      expect(node.textContent).toBe(SENTENCE);
    }
    expect(written.filter((words) => words === SENTENCE)).toHaveLength(2);
  });

  it.each([
    ["*Compare* is pressed", async (h: ReturnType<typeof harness>) => h.click("compare")],
    ["the file changes again", async (h: ReturnType<typeof harness>) => h.external(difference("one", "h0", "again", "h4"))],
    ["another note is opened", async (h: ReturnType<typeof harness>) => void (await h.api.loadNote("b", "b.md", "h0"))],
    [
      "the notice is minimised",
      async (h: ReturnType<typeof harness>) => {
        await h.wrapper.get('[data-testid="external-conflict"]').trigger("keydown", { key: "Escape" });
        await h.click("external-dot");
      },
    ],
  ])("the line goes when %s", async (_, then) => {
    const { h, f } = await reading();
    f.savePatch.mockResolvedValue(written("h9")); // so that the note can be left
    f.readFile.mockRejectedValueOnce({ kind: "io" });
    await h.click("take-theirs");
    expect(failed(h).text()).toBe(SENTENCE);
    await then(h);
    await vi.advanceTimersByTimeAsync(0);
    const line = h.wrapper.find('[data-testid="external-read-failed"]');
    expect(line.exists() ? line.text() : "").toBe("");
  });

  it("*Keep mine* whose rebase cannot read the file says so", async () => {
    const { h, f } = await reading();
    f.rebaseBuffer.mockRejectedValueOnce({ kind: "io" });
    await h.click("keep-mine");
    expect(failed(h).text()).toBe(SENTENCE);
    expect(card(h)).toBe(true);
  });

  it.each(["keep-mine", "take-theirs"])("%s on a file that has moved on keeps the choice when the difference cannot be fetched", async (button) => {
    const { h, f } = await reading();
    f.set("newer", "h3");
    await h.click(button);
    expect(card(h)).toBe(true);
    expect(h.api.getText()).toBe("!one");
    await h.click(button);
    expect(card(h)).toBe(false);
    expect(h.api.getText()).toBe(button === "keep-mine" ? "!one" : "newer");
  });
});
