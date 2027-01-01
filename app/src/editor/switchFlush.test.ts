// Task #390, editor half (NFR-REL-01, FR-EDT-01; architecture.md 3.1.1 item 6): a vault switch may not lose text.
// The numbers in the names are the tests of the ruling's brief.

import { undo } from "@codemirror/commands";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { changed, deferred, harness, IO, STALE, tick, written } from "@/editor/switchHarness";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import type { FileWritten } from "@/ipc/generated/FileWritten";

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

/** Refused: what was there is there, can be undone, and can be typed into. */
function expectAsBefore(h: ReturnType<typeof harness>, text: string) {
  expect(h.readOnly()).toBe(false);
  expect(h.api.getText()).toBe(text);
  expect(h.view.state.selection.main.head).toBe(text.length);
}

describe("saved: false, and nothing is lost", () => {
  it("(1) a save that fails: the same text, selection and history, and the timer saves once saving works", async () => {
    const save = vi.fn().mockRejectedValue(IO);
    const h = harness({ savePatch: save });
    await h.open();
    h.type("!");
    await h.close();
    expect(h.acks()).toEqual([false]);
    expect(h.api.switchRefusal()).toEqual({ path: "a.md", cause: "unwritable" });
    expect(h.wrapper.emitted("save-outcome")).toHaveLength(1); // the failure has its line, as any save's
    await h.cancel();
    expectAsBefore(h, "one!");
    save.mockResolvedValue(written("h1"));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(save).toHaveBeenCalledTimes(2);
    expect(h.api.switchRefusal()).toBeNull();
    undo(h.view);
    expect(h.api.getText()).toBe("one");
  });

  it("(2) a conflict", async () => {
    const h = harness();
    await h.open();
    h.type("X", 0);
    await h.external(changed("h2", "h0", 0, "Y"));
    await h.close();
    expect(h.acks()).toEqual([false]);
    expect(h.api.switchRefusal()?.cause).toBe("conflict");
    await h.cancel();
    expect(h.api.getText()).toBe("Xone");
  });

  it.each([
    ["with typed text", "X", "deleted-typed"],
    ["with none", "", "deleted"],
  ])("(2) a deleted note %s", async (_, typed, cause) => {
    const h = harness();
    await h.open();
    if (typed) h.type(typed);
    await h.external({ kind: "deleted", path: "a.md", vault_id: "vA" });
    await h.close();
    expect(h.acks()).toEqual([false]);
    expect(h.api.switchRefusal()?.cause).toBe(cause);
    expect(h.ipc.writeFile).not.toHaveBeenCalled();
    expect(await h.api.unsafeToClose()).toEqual({ path: "a.md", cause });
  });

  it("(2) a flush that throws", async () => {
    const h = harness({
      savePatch: vi.fn(() => {
        throw new Error("no transport");
      }),
    });
    await h.open();
    h.type("!");
    await h.close();
    expect(h.acks()).toEqual([false]);
  });

  it("(3) a note that could not be registered and whose save is refused as stale", async () => {
    const h = harness({
      noteOpened: vi.fn().mockRejectedValue(STALE),
      readFile: vi.fn().mockRejectedValue(IO),
      savePatch: vi.fn().mockRejectedValue(STALE),
      requestExternalDiff: vi.fn().mockRejectedValue(STALE),
    });
    await h.open();
    h.type("!");
    await h.close();
    expect(h.acks()).toEqual([false]);
    expect(h.api.getText()).toBe("one!");
    expect(h.api.switchRefusal()?.cause).toBe("conflict");
  });

  it("(4) a second try on the same vault flushes and acks again, and can switch", async () => {
    const save = vi.fn().mockRejectedValueOnce(IO).mockResolvedValue(written("h1"));
    const h = harness({ savePatch: save });
    await h.open();
    h.type("!");
    await h.close(1);
    await h.cancel(1);
    h.type("?");
    await h.close(2);
    expect(h.acks()).toEqual([false, true]);
    expect(vi.mocked(h.ipc.flushAck).mock.calls[1]?.[0].attempt).toBe(2);
  });
});

describe("which closing and which cancel count", () => {
  it("(5) a closing that arrives after its Err, then its cancel: writable at the end", async () => {
    const h = harness();
    await h.open();
    await h.close(1);
    expect(h.readOnly()).toBe(true); // the answer of choose_vault does not lift it
    await h.cancel(1);
    expect(h.readOnly()).toBe(false);
  });

  it("(6) a refused switch, then a window close, then the late cancel: stays read-only", async () => {
    const h = harness();
    await h.open();
    await h.close(1);
    await h.close(2);
    await h.cancel(1);
    expect(h.readOnly()).toBe(true);
    await h.close(1); // nor does an old closing ack again
    expect(h.acks()).toEqual([true, true]);
  });

  it("(7) a save slower than the deadline: no ack before it resolves, and the timers save what is typed after", async () => {
    const slow = deferred<FileWritten>();
    const save = vi.fn().mockReturnValueOnce(slow.promise).mockResolvedValue(written("h2"));
    const h = harness({ savePatch: save });
    await h.open();
    h.type("!");
    await h.close();
    await vi.advanceTimersByTimeAsync(5000);
    expect(h.acks()).toEqual([]);
    await h.cancel(); // serat-app gave up at its deadline
    h.type("?");
    slow.resolve(written("h1"));
    await tick();
    expect(save).toHaveBeenCalledTimes(1); // the cancelled flush starts no further save
    await vi.advanceTimersByTimeAsync(1000);
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[1]?.[0].base_hash).toBe("h1");
  });
});

describe("(8) nothing changes the note while the editor is read-only", () => {
  const changes = async (h: ReturnType<typeof harness>) => {
    await expect(h.api.insertLink({ path: "b.md", note: true })).resolves.toBeNull();
    undo(h.view);
    h.view.dispatch({ changes: { from: 0, insert: "[[c]]" }, userEvent: "input.complete" });
    await h.external(changed("h2", "h1", 0, "Y"));
  };

  it("between the ack and vault://opened", async () => {
    const h = harness();
    await h.open();
    h.type("!");
    await h.close();
    expect(h.acks()).toEqual([true]);
    await changes(h);
    expect(h.api.getText()).toBe("one!");
    expect(h.ipc.savePatch).toHaveBeenCalledTimes(1);
  });

  it("between app://closing and a cancel, after which the external change is applied", async () => {
    const h = harness();
    await h.open();
    h.type("!");
    await h.close();
    await changes(h);
    expect(h.api.getText()).toBe("one!");
    await h.cancel();
    expect(h.api.getText()).toBe("Yone!");
  });

  it.each(["keep-mine", "take-theirs"])("%s pressed before the closing and answered before the cancel", async (button) => {
    const read = deferred<{ path: string; text: string; hash: string; mtime_ms: number }>();
    const h = harness({ readFile: vi.fn().mockReturnValueOnce(read.promise) });
    await h.open();
    h.type("X", 0);
    // Positions that are not in the base: a conflict with no edit script, so that both buttons read the disk.
    await h.external({ ...changed("h2", "h0", 0, "Y"), edits: [{ from: { line: 9, col: 0 }, to: { line: 9, col: 0 }, insert: "Y" }] } as ExternalChange);
    await h.click(button);
    await h.close();
    read.resolve({ path: "a.md", text: "Yone", hash: "h2", mtime_ms: 0 });
    await tick();
    expect(h.acks()).toEqual([false]);
    expect(h.api.getText()).toBe("Xone");
    expect(h.wrapper.find(`[data-testid="${button}"]`).exists()).toBe(true);
    await h.cancel();
    vi.mocked(h.ipc.readFile).mockResolvedValue({ path: "a.md", text: "Yone", hash: "h2", mtime_ms: 0 } as never);
    vi.mocked(h.ipc.rebaseBuffer).mockResolvedValue([]);
    await h.click(button);
    expect(h.wrapper.find(`[data-testid="${button}"]`).exists()).toBe(false);
    expect(h.api.getText()).toBe(button === "keep-mine" ? "Xone" : "Yone");
  });

  it("a clean note whose deletion arrives between the closing and the ack", async () => {
    const h = harness();
    await h.open();
    h.type("!");
    const slow = deferred<FileWritten>();
    vi.mocked(h.ipc.savePatch).mockReturnValueOnce(slow.promise);
    await h.close();
    await h.external({ kind: "deleted", path: "a.md", vault_id: "vA" });
    slow.resolve(written("h1"));
    await tick();
    expect(h.acks()).toEqual([false]);
  });
});

describe("(9) a page whose vault id is not the event's", () => {
  it("without unsaved text answers saved", async () => {
    const h = harness();
    await h.open();
    await h.close(1, "v7");
    expect(h.acks()).toEqual([true]);
    expect(vi.mocked(h.ipc.flushAck).mock.calls[0]?.[0].vault_id).toBe("v7");
  });

  it.each([
    ["succeeds", true],
    ["fails", false],
  ])("with unsaved text saves first, and answers what came of it: the save %s", async (_, ok) => {
    const save = ok ? vi.fn(async () => written("h1")) : vi.fn().mockRejectedValue(IO);
    const h = harness({ savePatch: save });
    await h.open();
    h.type("!");
    await h.close(1, "v7");
    expect(save).toHaveBeenCalledTimes(1);
    expect(save.mock.invocationCallOrder[0]!).toBeLessThan(vi.mocked(h.ipc.flushAck).mock.invocationCallOrder[0]!);
    expect(h.acks()).toEqual([ok]);
  });
});

describe("what counts as saved", () => {
  it.each([{ kind: "not_writable", path: "a.md" }, { kind: "line_endings_would_fuse", path: "a.md", line: 1 }])(
    "(10) a word deleted and typed again after a $kind refusal is clean, and the switch goes through",
    async (refusal) => {
      const save = vi.fn().mockRejectedValue(refusal);
      const h = harness({ savePatch: save });
      await h.open("one two");
      h.type("!");
      await vi.advanceTimersByTimeAsync(1000);
      h.view.dispatch({ changes: { from: 7, to: 8 }, userEvent: "delete" });
      h.view.dispatch({ changes: { from: 4, to: 7 }, userEvent: "delete" });
      h.type("two", 4);
      expect(await h.api.unsafeToClose()).toBeNull();
      await h.close();
      expect(h.acks()).toEqual([true]);
      expect(save).toHaveBeenCalledTimes(1);
    },
  );

  it("(11) a switch with saved text behaves as before", async () => {
    const h = harness();
    await h.open();
    await h.close();
    expect(h.acks()).toEqual([true]);
    expect(h.ipc.savePatch).not.toHaveBeenCalled();
  });
});

// #428 met #390 and #392: a note that starts with a byte order mark keeps it first, and the caret behind it, on the
// paths those tasks added or changed.
describe("a note that starts with a byte order mark", () => {
  const BOM = "\uFEFF";
  const head = (h: ReturnType<typeof harness>) => h.view.state.selection.main.head;
  const expectMarkKept = (h: ReturnType<typeof harness>, text: string) => {
    expect(h.api.getText()).toBe(BOM + text);
    expect(head(h)).toBeGreaterThanOrEqual(1);
  };
  /** Typed at the very start, as a key with the caret sent there would be. */
  const typeAtStart = (h: ReturnType<typeof harness>, insert: string) => {
    h.view.dispatch({ selection: { anchor: 0 } });
    h.view.dispatch({ changes: { from: head(h), insert }, selection: { anchor: head(h) + insert.length }, userEvent: "input.type" });
  };
  const sent = (h: ReturnType<typeof harness>) => vi.mocked(h.ipc.savePatch).mock.calls.map(([a]) => a.patches);
  const behindMark = (insert: string) => [{ from: { line: 0, col: 1 }, to: { line: 0, col: 1 }, insert }];

  it("text typed while another vault is being picked is saved behind the mark", async () => {
    const h = harness();
    await h.open(`${BOM}one`);
    typeAtStart(h, "X");
    await h.close();
    expect(h.acks()).toEqual([true]);
    expect(sent(h)).toEqual([behindMark("X")]);
    expectMarkKept(h, "Xone");
  });

  it("an external change that rewrites the start keeps the mark and the caret behind it", async () => {
    const h = harness();
    await h.open(`${BOM}one`);
    await h.external({
      ...changed("h2", "h0", 0, ""),
      edits: [{ from: { line: 0, col: 0 }, to: { line: 0, col: 4 }, insert: `${BOM}theirs` }],
    } as ExternalChange);
    expectMarkKept(h, "theirs");
    typeAtStart(h, "X");
    await vi.advanceTimersByTimeAsync(1000);
    expect(sent(h)).toEqual([behindMark("X")]);
  });

  it("an external change held during a refused switch keeps them after the cancel", async () => {
    const h = harness();
    await h.open(`${BOM}one`);
    await h.close();
    await h.external(changed("h2", "h0", 1, "Y"));
    await h.cancel();
    expectMarkKept(h, "Yone");
  });

  it("*Take theirs* keeps the mark and the caret behind it", async () => {
    const h = harness({ readFile: vi.fn().mockResolvedValue({ path: "a.md", text: `${BOM}theirs`, hash: "h2", mtime_ms: 0 }) });
    await h.open(`${BOM}one`);
    typeAtStart(h, "X");
    // Positions that are not in the base: a conflict with no edit script, so that the button reads the disk.
    await h.external({ ...changed("h2", "h0", 0, "Y"), edits: [{ from: { line: 9, col: 0 }, to: { line: 9, col: 0 }, insert: "Y" }] } as ExternalChange);
    h.view.dispatch({ selection: { anchor: 1 } });
    await h.click("take-theirs");
    expectMarkKept(h, "theirs");
    typeAtStart(h, "Z");
    await vi.advanceTimersByTimeAsync(1000);
    expect(sent(h).at(-1)).toEqual(behindMark("Z"));
  });

  it("a note loaded again over its own last save (#392) keeps the mark", async () => {
    const h = harness();
    await h.open(`${BOM}one`);
    typeAtStart(h, "X");
    expect(await h.api.loadNote(`${BOM}one`, "a.md", "h0")).toBe(true); // read before the save it now makes
    expectMarkKept(h, "Xone");
    expect(sent(h)).toEqual([behindMark("X")]);
    typeAtStart(h, "Y");
    await vi.advanceTimersByTimeAsync(1000);
    expect(sent(h).at(-1)).toEqual(behindMark("Y"));
    expectMarkKept(h, "YXone");
  });
});

// Review of #390 (S2 to S4): each test fails without the line it names.
describe("what holds during a switch and after it", () => {
  const BOM = "\uFEFF";
  type Read = { path: string; text: string; hash: string; mtime_ms: number };
  const file = (text: string, hash: string): Read => ({ path: "a.md", text, hash, mtime_ms: 0 });
  /** Positions that are not in the base: a conflict with no edit script, so that the buttons read the disk. */
  const conflicting = () =>
    ({ ...changed("h2", "h0", 0, "Y"), edits: [{ from: { line: 9, col: 0 }, to: { line: 9, col: 0 }, insert: "Y" }] }) as ExternalChange;
  const vm = (h: ReturnType<typeof harness>) => h.wrapper.vm as unknown as { triggerSave(): Promise<unknown>; baseHash(): string };

  it("the save command recreates no deleted note until the switch is over (S2)", async () => {
    const h = harness({ writeFile: vi.fn().mockResolvedValue(written("h2")) });
    await h.open();
    h.type("!");
    await h.close();
    expect(h.acks()).toEqual([true]);
    await h.external({ kind: "deleted", path: "a.md", vault_id: "vA" });
    await vm(h).triggerSave();
    expect(h.ipc.writeFile).not.toHaveBeenCalled();
    await h.cancel();
    await vm(h).triggerSave();
    expect(h.ipc.writeFile).toHaveBeenCalledTimes(1);
  });

  it("a deletion reported while a reload waits for its save is not forgotten (S3)", async () => {
    const slow = deferred<FileWritten>();
    const h = harness({ savePatch: vi.fn().mockReturnValueOnce(slow.promise) });
    await h.open();
    h.type("!");
    const loaded = h.api.loadNote("one", "a.md", "h0");
    await tick();
    await h.external({ kind: "deleted", path: "a.md", vault_id: "vA" });
    slow.resolve(written("h1"));
    expect(await loaded).toBe(true);
    await tick();
    expect(h.wrapper.get('[data-testid="external-notice"]').text()).toContain("deleted on disk");
    await h.close();
    expect(h.acks()).toEqual([false]);
  });

  it("*Keep mine* asks again for what was typed while it was asking (S4a)", async () => {
    const first = deferred<never[]>();
    const second = [{ from: { line: 0, col: 1 }, to: { line: 0, col: 7 }, insert: "XoneZ" }];
    const h = harness({
      readFile: vi.fn().mockResolvedValue(file(`${BOM}theirs`, "h2")),
      rebaseBuffer: vi.fn().mockReturnValueOnce(first.promise).mockResolvedValueOnce(second),
    });
    await h.open(`${BOM}one`);
    h.type("X", 1);
    await h.external(conflicting());
    await h.click("keep-mine");
    h.type("Z");
    first.resolve([]);
    await tick();
    expect(vi.mocked(h.ipc.rebaseBuffer).mock.calls.map(([a]) => a.buffer)).toEqual([`${BOM}Xone`, `${BOM}XoneZ`]);
    await vi.advanceTimersByTimeAsync(1000);
    expect(vi.mocked(h.ipc.savePatch).mock.calls.at(-1)![0].patches).toEqual(second);
  });

  it("a registration that reads the file waits for the save that is running (S4c)", async () => {
    const read = deferred<Read>();
    const slow = deferred<FileWritten>();
    const h = harness({
      noteOpened: vi.fn().mockRejectedValueOnce(STALE).mockResolvedValue(undefined),
      readFile: vi.fn().mockReturnValueOnce(read.promise),
      savePatch: vi.fn().mockReturnValueOnce(slow.promise),
    });
    await h.open();
    h.type("!");
    await vi.advanceTimersByTimeAsync(1000);
    read.resolve(file("one!", "h1"));
    await tick();
    expect(h.wrapper.find('[data-testid="external-conflict"]').exists()).toBe(false);
    slow.resolve(written("h1"));
    await tick();
    expect(h.wrapper.find('[data-testid="external-conflict"]').exists()).toBe(false);
    expect(vi.mocked(h.ipc.noteOpened).mock.calls.at(-1)![0].base_hash).toBe("h1");
  });

  it("a registration refused during a switch reads nothing and changes nothing (S4d)", async () => {
    const refused = deferred<void>();
    const h = harness({
      noteOpened: vi.fn().mockReturnValueOnce(refused.promise).mockResolvedValue(undefined),
      readFile: vi.fn().mockResolvedValue(file("two", "h9")),
    });
    await h.open();
    await h.close();
    refused.reject(STALE);
    await tick();
    expect(h.ipc.readFile).not.toHaveBeenCalled();
    expect(h.api.getText()).toBe("one");
  });

  it("*Keep mine* answered during a switch leaves the conflict as it was (S4e)", async () => {
    const rebased = deferred<never[]>();
    const h = harness({
      readFile: vi.fn().mockResolvedValue(file("theirs", "h2")),
      rebaseBuffer: vi.fn().mockReturnValueOnce(rebased.promise),
      // The save behind the closing never returns: nothing but the answer to *Keep mine* acts on the conflict.
      savePatch: vi.fn(() => new Promise<FileWritten>(() => {})),
    });
    await h.open();
    h.type("X", 0);
    await h.external(conflicting());
    await h.click("keep-mine");
    await h.close();
    rebased.resolve([]);
    await tick();
    expect(vm(h).baseHash()).toBe("h0");
    expect(h.wrapper.find('[data-testid="external-conflict"]').exists()).toBe(true);
  });

  it.each([
    ["gains", "one", `${BOM}two`],
    ["loses", `${BOM}one`, "two"],
  ])("newer text that %s the byte order mark, taken at registration, is the base and nothing is unsaved", async (_, text, disk) => {
    const h = harness({
      noteOpened: vi.fn().mockRejectedValueOnce(STALE).mockResolvedValue(undefined),
      readFile: vi.fn().mockResolvedValue(file(disk, "h9")),
    });
    await h.open(text);
    await tick();
    expect(h.api.getText()).toBe(disk);
    expect(vm(h).baseHash()).toBe("h9");
    await vi.advanceTimersByTimeAsync(2000);
    await h.close();
    expect(h.acks()).toEqual([true]);
    expect(h.ipc.savePatch).not.toHaveBeenCalled();
  });

  it("a word deleted and typed again counts as saved, and the caret stays behind the mark", async () => {
    const h = harness();
    await h.open(`${BOM}one`);
    h.view.dispatch({ changes: { from: 1, to: 4 }, selection: { anchor: 1 }, userEvent: "delete" });
    h.type("one", 1);
    await h.close();
    expect(h.acks()).toEqual([true]);
    h.view.dispatch({ selection: { anchor: 0 } });
    expect(h.view.state.selection.main.head).toBe(1);
    await h.cancel();
    h.view.dispatch({ selection: { anchor: 0 } });
    expect(h.view.state.selection.main.head).toBe(1);
    expect(h.api.getText()).toBe(`${BOM}one`);
  });
});
