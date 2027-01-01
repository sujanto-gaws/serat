// Task #391, first half (NFR-REL-01, FR-EDT-01; ADR-0016 §2 and §3, "A refused registration"): the editor does not
// ignore the answer of note_opened. The numbers are the tests of the brief (architecture.md 3.1.1); (9) is in
// AppReload.test.ts, where a note is reopened.

import { undo } from "@codemirror/commands";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { deferred, harness, IO, STALE, tick, written } from "@/editor/switchHarness";
import type { FileWritten } from "@/ipc/generated/FileWritten";

const file = (text: string, hash: string) => ({ path: "a.md", text, hash, mtime_ms: 0 }) as never;
const stale = (current_hash: string) => ({ ...STALE, current_hash });
/** The idle save. */
const idle = () => vi.advanceTimersByTimeAsync(1000);

type Harness = ReturnType<typeof harness>;
const hashes = (h: Harness) => vi.mocked(h.ipc.noteOpened).mock.calls.map(([a]) => a.base_hash);
const conflictShown = (h: Harness) => h.wrapper.find('[data-testid="keep-mine"]').exists();
const focusWindow = async () => {
  window.dispatchEvent(new Event("focus"));
  await tick();
};

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("a refused registration", () => {
  it("(1) stale with nothing typed: the file's text is shown and registered, and the undo history kept", async () => {
    const noteOpened = vi.fn().mockRejectedValueOnce(IO).mockRejectedValueOnce(IO).mockRejectedValueOnce(stale("h9")).mockResolvedValue(undefined);
    const h = harness({ noteOpened, readFile: vi.fn().mockResolvedValue(file("one! new", "h9")) });
    await h.open();
    h.type("!");
    await idle();
    await focusWindow();
    expect(h.api.getText()).toBe("one! new");
    expect(hashes(h)).toEqual(["h0", "h1", "h1", "h9"]);
    expect(conflictShown(h)).toBe(false);
    expect(h.wrapper.emitted("buffer-touched")).toHaveLength(1);
    undo(h.view);
    expect(h.api.getText()).toBe("one new");
  });

  it("(2) stale after typing: the text stays, and the conflict is shown at once", async () => {
    const answer = deferred<void>();
    const h = harness({ noteOpened: vi.fn().mockReturnValueOnce(answer.promise), readFile: vi.fn().mockResolvedValue(file("new", "h9")) });
    await h.open();
    h.type("!");
    answer.reject(stale("h9"));
    await tick();
    expect(conflictShown(h)).toBe(true);
    expect(h.api.getText()).toBe("one!");
    expect(h.ipc.savePatch).not.toHaveBeenCalled();
  });

  it("(3) a key typed while the file is read again stays, and is a conflict", async () => {
    const read = deferred<never>();
    const h = harness({ noteOpened: vi.fn().mockRejectedValueOnce(stale("h9")), readFile: vi.fn().mockReturnValue(read.promise) });
    await h.open();
    h.type("!");
    read.resolve(file("new", "h9"));
    await tick();
    expect(conflictShown(h)).toBe(true);
    expect(h.api.getText()).toBe("one!");
  });

  it.each([
    ["nothing more typed", false, false],
    ["more typed", true, false],
    ["the save's own answer after the refusal", false, true],
  ])("(4) a save lands before a slow note_opened that answers with its hash: %s", async (_, more, saveLast) => {
    const answer = deferred<void>();
    const save = deferred<FileWritten>();
    const h = harness({
      noteOpened: vi.fn().mockReturnValueOnce(answer.promise).mockResolvedValue(undefined),
      savePatch: vi.fn().mockReturnValueOnce(save.promise).mockResolvedValue(written("h2")),
      readFile: vi.fn(),
    });
    await h.open();
    h.type("!");
    await idle();
    if (saveLast) answer.reject(stale("h1"));
    await tick();
    save.resolve(written("h1"));
    await tick();
    if (more) h.type("?");
    if (!saveLast) answer.reject(stale("h1"));
    await tick();
    expect(hashes(h)).toEqual(["h0", "h1"]);
    expect(h.ipc.readFile).not.toHaveBeenCalled();
    expect(conflictShown(h)).toBe(false);
    expect(h.api.getText()).toBe(more ? "one!?" : "one!");
    undo(h.view);
    expect(h.api.getText()).toBe(more ? "one!" : "one");
  });

  it("(5) accepted for the older hash after a save: released, and registered again", async () => {
    const answer = deferred<void>();
    const h = harness({ noteOpened: vi.fn().mockReturnValueOnce(answer.promise).mockResolvedValue(undefined) });
    await h.open();
    h.type("!");
    await idle();
    answer.resolve();
    await tick();
    expect(hashes(h)).toEqual(["h0", "h1"]);
    expect(vi.mocked(h.ipc.noteClosed).mock.calls).toEqual([[{ path: "a.md", base_hash: "h0" }]]);
  });

  it("(5) accepted for the base while the editor is read-only: registered, and not asked again after a cancel", async () => {
    const answer = deferred<void>();
    const h = harness({ noteOpened: vi.fn().mockReturnValueOnce(answer.promise).mockResolvedValue(undefined) });
    await h.open();
    await h.close();
    answer.resolve();
    await tick();
    await h.cancel();
    await focusWindow();
    expect(hashes(h)).toEqual(["h0"]);
    expect(h.ipc.noteClosed).not.toHaveBeenCalled();
  });

  it("(6) a difference asked for that is stale at the buffer's own base is no conflict", async () => {
    const save = vi.fn().mockRejectedValueOnce(stale("h9")).mockResolvedValue(written("h1"));
    const h = harness({
      noteOpened: vi.fn().mockRejectedValueOnce(IO).mockResolvedValue(undefined),
      savePatch: save,
      requestExternalDiff: vi.fn().mockRejectedValue(stale("h0")),
    });
    await h.open();
    h.type("!");
    await idle();
    expect(conflictShown(h)).toBe(false);
    await idle();
    expect(save).toHaveBeenCalledTimes(2);
    expect(h.api.switchRefusal()).toBeNull();
    expect(hashes(h)).toEqual(["h0", "h0"]); // a new run registered it
  });

  it("(7) failed with Io: registered after the next save that succeeds", async () => {
    const h = harness({ noteOpened: vi.fn().mockRejectedValueOnce(IO).mockResolvedValue(undefined) });
    await h.open();
    expect(hashes(h)).toEqual(["h0"]);
    h.type("!");
    await idle();
    expect(hashes(h)).toEqual(["h0", "h1"]);
  });

  it("(7) failed with Io and nothing typed: registered when the window gets the focus", async () => {
    const h = harness({ noteOpened: vi.fn().mockRejectedValueOnce(IO).mockResolvedValue(undefined) });
    await h.open();
    await focusWindow();
    await focusWindow();
    expect(hashes(h)).toEqual(["h0", "h0"]);
  });

  it("(8) refused each time with a new hash: three calls, and no more until the window gets the focus", async () => {
    let n = 0;
    const h = harness({
      noteOpened: vi.fn().mockRejectedValue(stale("new")),
      readFile: vi.fn(async () => file(`text ${++n}`, `r${n}`)),
    });
    await h.open();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(hashes(h)).toEqual(["h0", "r1", "r2"]);
    await focusWindow();
    expect(h.ipc.noteOpened).toHaveBeenCalledTimes(6);
  });
});
