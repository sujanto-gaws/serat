// Task #444 (NFR-REL-01, FR-VLT-05, US-03, US-06; ADR-0008, ADR-0016 §3): a note that could not be registered. A
// file that is not found then is a deleted note, and a registration that failed on I/O is tried again with no key
// pressed. Nothing here writes a file that was deleted, or over one that another program made, without being asked.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { harness, IO, STALE, tick, written } from "@/editor/switchHarness";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

const GONE = { kind: "not_found", path: "a.md" };
/** One pace of a failed save. */
const PACE = 1800;

/** serat-app over one file, which may be gone, unreadable or elsewhere. */
function backend(text = "one") {
  const disk: { text: string | null; hash: string; refusal: unknown } = { text, hash: "h0", refusal: null };
  const read = () => {
    if (disk.refusal) throw disk.refusal;
    if (disk.text === null) throw GONE;
  };
  return {
    disk,
    noteOpened: vi.fn(async (a: { base_hash: string }) => {
      read();
      if (a.base_hash !== disk.hash) throw { ...STALE, current_hash: disk.hash };
    }),
    readFile: vi.fn(async () => {
      read();
      return { path: "a.md", text: disk.text!, hash: disk.hash, mtime_ms: 0, bytes: 0 };
    }),
    // Never registered, or gone: serat-app has no bytes of the base to compare with.
    requestExternalDiff: vi.fn(async () => {
      read();
      throw { ...STALE, current_hash: disk.hash };
    }),
    savePatch: vi.fn(async (a: { base_hash: string }) => {
      read();
      if (a.base_hash !== disk.hash) throw { ...STALE, current_hash: disk.hash };
      return written("h1");
    }),
    writeFile: vi.fn(async (a: { text: string }) => {
      if (disk.text !== null) throw { ...STALE, current_hash: disk.hash };
      Object.assign(disk, { text: a.text, hash: "h5" });
      return written("h5");
    }),
  };
}

async function opened(change: (disk: ReturnType<typeof backend>["disk"]) => void, typed = "") {
  const b = backend();
  const h = harness(b);
  change(b.disk); // between the read and the registration
  await h.api.loadNote("one", "a.md", "h0");
  if (typed) h.type(typed);
  await tick();
  return { h, b };
}

const notice = (h: ReturnType<typeof harness>) => h.wrapper.find('[data-testid="external-notice"]');
const saysDeleted = (h: ReturnType<typeof harness>) => notice(h).exists() && notice(h).text().includes("deleted on disk");
const card = (h: ReturnType<typeof harness>) => h.wrapper.find('[data-testid="external-conflict"]').exists();
const save = async (h: ReturnType<typeof harness>) => {
  await (h.wrapper.vm as unknown as { triggerSave(): Promise<unknown> }).triggerSave();
  await tick();
};
const later = async (ms = PACE) => {
  await vi.advanceTimersByTimeAsync(ms);
  await tick();
};

describe("a note deleted before it is registered", () => {
  it("is said at once, typed in, and recreated once by the save command and by nothing else", async () => {
    const { h, b } = await opened((disk) => (disk.text = null));
    expect(saysDeleted(h)).toBe(true);
    h.type("!");
    await later(60_000);
    expect(b.writeFile).not.toHaveBeenCalled();
    expect(b.savePatch).not.toHaveBeenCalled();
    await save(h);
    await save(h);
    expect(b.writeFile).toHaveBeenCalledTimes(1);
    expect(b.disk.text).toBe("one!");
    expect(saysDeleted(h)).toBe(false);
    // Watched from then on, with what was written, and not asked about again.
    await later();
    expect(b.noteOpened.mock.calls.at(-1)![0].base_hash).toBe("h5");
    const calls = b.noteOpened.mock.calls.length;
    await later(10_000);
    expect(b.noteOpened).toHaveBeenCalledTimes(calls);
  });

  it("with text typed before the answer: the text is kept and nothing is written", async () => {
    const { h, b } = await opened((disk) => (disk.text = null), "!");
    await later(60_000);
    expect(saysDeleted(h)).toBe(true);
    expect(h.api.getText()).toBe("one!");
    expect(b.writeFile).not.toHaveBeenCalled();
  });

  it.each(["", "!"])("made again by another program before the save (typed %j): refused, and the user chooses", async (typed) => {
    const { h, b } = await opened((disk) => (disk.text = null), typed);
    Object.assign(b.disk, { text: "theirs", hash: "h7" });
    await save(h); // before any retry has seen it
    expect(b.disk.text).toBe("theirs");
    expect(card(h)).toBe(true);
    expect(h.api.getText()).toBe(`one${typed}`);
    await later(10_000);
    await save(h);
    expect(b.disk.text).toBe("theirs");
    expect(b.writeFile).toHaveBeenCalledTimes(1);
  });

  it.each(["", "!"])("comes back with the same bytes (typed %j): the deletion is lifted and the text saved", async (typed) => {
    const { h, b } = await opened((disk) => (disk.text = null), typed);
    b.disk.text = "one";
    await later();
    await later();
    expect(saysDeleted(h)).toBe(false);
    expect(h.api.getText()).toBe(`one${typed}`);
    expect(b.savePatch).toHaveBeenCalledTimes(typed ? 1 : 0);
    expect(b.writeFile).not.toHaveBeenCalled();
  });

  it("comes back with other text and nothing typed: the file's text is taken", async () => {
    const { h, b } = await opened((disk) => (disk.text = null));
    Object.assign(b.disk, { text: "new", hash: "h7" });
    await later();
    await later();
    expect(h.api.getText()).toBe("new");
    expect(saysDeleted(h)).toBe(false);
    expect(b.writeFile).not.toHaveBeenCalled();
    expect(b.savePatch).not.toHaveBeenCalled();
  });

  it("comes back with other text and something typed: the text stays and the user chooses", async () => {
    const { h, b } = await opened((disk) => (disk.text = null), "!");
    Object.assign(b.disk, { text: "new", hash: "h7" });
    await later();
    await later();
    expect(card(h)).toBe(true);
    expect(h.api.getText()).toBe("one!");
    expect(b.writeFile).not.toHaveBeenCalled();
    expect(b.savePatch).not.toHaveBeenCalled();
  });

  it("comes back online only: still not overwritten, and seen once it is readable", async () => {
    const { h, b } = await opened((disk) => (disk.text = null));
    Object.assign(b.disk, { text: "new", hash: "h7", refusal: { kind: "not_local", path: "a.md" } });
    await later(10_000);
    Object.assign(b.disk, { refusal: null });
    await later();
    await later();
    expect(h.api.getText()).toBe("new");
    expect(b.writeFile).not.toHaveBeenCalled();
  });

  it.each(["", "!"])("a vault switch or a close (typed %j) is refused, writes nothing and asks nothing meanwhile", async (typed) => {
    const { h, b } = await opened((disk) => (disk.text = null), typed);
    await h.close();
    expect(h.acks()).toEqual([false]);
    const calls = b.noteOpened.mock.calls.length;
    await later(10_000);
    expect(b.noteOpened).toHaveBeenCalledTimes(calls);
    expect(b.writeFile).not.toHaveBeenCalled();
    expect(h.api.getText()).toBe(`one${typed}`);
    await h.cancel();
    await later();
    expect(b.noteOpened.mock.calls.length).toBeGreaterThan(calls);
  });

  it("an answer that comes after the note was recreated reports no deletion", async () => {
    const b = backend();
    let answer!: (e: unknown) => void;
    b.noteOpened.mockRejectedValueOnce(GONE).mockImplementationOnce(() => new Promise((_, reject) => (answer = reject)));
    b.disk.text = null;
    // The same text has the same hash: the base does not move, and only the recreation shows that it was written.
    b.writeFile.mockImplementationOnce(async (a) => {
      Object.assign(b.disk, { text: a.text, hash: "h0" });
      return written("h0");
    });
    const h = harness(b);
    await h.api.loadNote("one", "a.md", "h0");
    await later(); // the retry is out
    await save(h); // recreated meanwhile
    answer(GONE);
    await tick();
    expect(saysDeleted(h)).toBe(false);
  });
});

describe("a registration refused for something else than a missing file", () => {
  it("on I/O is tried again on the pace of a failed save, with no key, and is no deletion", async () => {
    const { h, b } = await opened((disk) => (disk.refusal = IO));
    expect(b.noteOpened).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(PACE - 1);
    expect(b.noteOpened).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(b.noteOpened).toHaveBeenCalledTimes(2);
    expect(saysDeleted(h)).toBe(false);
    b.disk.refusal = null;
    await later();
    expect(b.noteOpened).toHaveBeenCalledTimes(3);
    await later(10_000);
    expect(b.noteOpened).toHaveBeenCalledTimes(3);
    expect(b.writeFile).not.toHaveBeenCalled();
  });

  it.each([
    ["online only", { kind: "not_local", path: "a.md" }],
    ["not UTF-8", { kind: "not_utf8", path: "a.md" }],
    ["unreadable", IO],
  ])("a file that is %s is no deletion, and the save command writes nothing over it", async (_, refusal) => {
    const { h, b } = await opened((disk) => (disk.refusal = refusal), "!");
    await later(10_000);
    await save(h);
    expect(saysDeleted(h)).toBe(false);
    expect(h.api.getText()).toBe("one!");
    expect(b.writeFile).not.toHaveBeenCalled();
  });

  it("then finds other text: taken as at any registration", async () => {
    const { h, b } = await opened((disk) => (disk.refusal = IO));
    Object.assign(b.disk, { refusal: null, text: "new", hash: "h7" });
    await later();
    expect(h.api.getText()).toBe("new");
  });

  it("then finds no file: a deleted note, with the typed text kept and nothing written", async () => {
    const { h, b } = await opened((disk) => (disk.refusal = IO), "!");
    await later(5000); // the save fails too
    Object.assign(b.disk, { refusal: null, text: null });
    await later();
    await later();
    expect(saysDeleted(h)).toBe(true);
    expect(h.api.getText()).toBe("one!");
    expect(b.writeFile).not.toHaveBeenCalled();
  });

  it("a read that fails on I/O after a stale registration is tried again too", async () => {
    const b = backend();
    Object.assign(b.disk, { text: "new", hash: "h7" });
    b.readFile.mockRejectedValueOnce(IO);
    const h = harness(b);
    await h.api.loadNote("one", "a.md", "h0");
    await later();
    expect(h.api.getText()).toBe("new");
  });

  it.each(["another note is opened", "the note is closed", "the editor is unmounted"])("is asked no more once %s", async (leave) => {
    const { h, b } = await opened((disk) => (disk.refusal = IO));
    if (leave === "another note is opened") {
      b.disk.refusal = null;
      await h.api.loadNote("one", "b.md", "h0");
    } else if (leave === "the note is closed") (h.wrapper.vm as unknown as { closeNote(): void }).closeNote();
    else h.wrapper.unmount();
    await tick();
    const calls = b.noteOpened.mock.calls.length;
    await later(10_000);
    expect(b.noteOpened).toHaveBeenCalledTimes(calls);
  });

  it("a vault switch with nothing unsaved goes through, and nothing is asked after its ack", async () => {
    const { h, b } = await opened((disk) => (disk.refusal = IO));
    await h.close();
    expect(h.acks()).toEqual([true]);
    const calls = b.noteOpened.mock.calls.length;
    await later(10_000);
    expect(b.noteOpened).toHaveBeenCalledTimes(calls);
  });
});

// A save was refused and the file then gone. The difference is answered here as serat-app answers it for a note
// that is not registered (editor.rs, `stale_against_disk`): an error, `not_found` while there is no file.
describe("a refused save that no conflict explains", () => {
  async function refusedThenGone() {
    const { h, b } = await opened((disk) => (disk.refusal = IO), "!");
    Object.assign(b.disk, { refusal: null, text: null });
    b.savePatch.mockRejectedValueOnce({ ...STALE, current_hash: "h7" });
    await vi.advanceTimersByTimeAsync(1000);
    return { h, b };
  }
  const back = (b: ReturnType<typeof backend>) => Object.assign(b.disk, { text: "new", hash: "h7" });
  const userIsAsked = (h: ReturnType<typeof harness>, b: ReturnType<typeof backend>) => {
    expect(card(h)).toBe(true);
    expect(saysDeleted(h)).toBe(false);
    expect(h.api.getText()).toBe("one!");
    expect(b.writeFile).not.toHaveBeenCalled();
    expect(b.disk.text).toBe("new");
  };

  it("is said as deleted by the next registration, and asked about when the file is back", async () => {
    const { h, b } = await refusedThenGone();
    await later();
    expect(saysDeleted(h)).toBe(true);
    back(b);
    await later();
    userIsAsked(h, b);
  });

  it("is asked about when the file is back before a registration has seen it gone", async () => {
    const { h, b } = await refusedThenGone();
    back(b);
    await later();
    userIsAsked(h, b);
  });

  it("is asked about after a switch that held the editor when the answer came, and was refused", async () => {
    const { h, b } = await refusedThenGone();
    await later();
    back(b);
    let answer!: () => void;
    b.noteOpened.mockImplementationOnce(() => new Promise((_, reject) => (answer = () => reject({ ...STALE, current_hash: "h7" }))));
    await later();
    await h.close();
    answer();
    await tick();
    expect(card(h)).toBe(false); // nothing is asked while the editor is held
    await h.cancel();
    await later();
    userIsAsked(h, b);
  });

  it.each([
    ["on I/O", IO],
    ["because the file is gone again", GONE],
  ])("is asked about again when the question fails %s", async (_, failure) => {
    const { h, b } = await refusedThenGone();
    await later();
    back(b);
    b.requestExternalDiff.mockRejectedValueOnce(failure);
    await later();
    expect(card(h)).toBe(false);
    await later();
    userIsAsked(h, b);
  });

  it("a failed read that ends late for the note before leaves this note's retry alone", async () => {
    const b = backend();
    let fail!: () => void;
    b.noteOpened.mockRejectedValueOnce({ ...STALE, current_hash: "h7" }).mockRejectedValue(IO);
    b.readFile.mockImplementationOnce(() => new Promise((_, reject) => (fail = () => reject(IO))));
    const h = harness(b);
    await h.api.loadNote("one", "a.md", "h0");
    await tick();
    await h.api.loadNote("two", "b.md", "h0");
    await tick();
    fail();
    await tick();
    const calls = b.noteOpened.mock.calls.length;
    await later();
    expect(b.noteOpened.mock.calls.length).toBe(calls + 1);
    expect(b.noteOpened.mock.calls.at(-1)![0]).toMatchObject({ path: "b.md" });
  });
});

// What follows the question in `register` (review of 600e244, S1).
describe("after the difference has been asked for at registration", () => {
  /** A refused save whose question failed, and the next registration asking again, with its answer held. */
  async function askingAgain() {
    const { h, b } = await opened((disk) => (disk.refusal = IO), "!");
    b.savePatch.mockRejectedValueOnce({ ...STALE, current_hash: "h7" });
    let answer!: (refusal: unknown) => void;
    b.requestExternalDiff
      .mockRejectedValueOnce(IO)
      .mockImplementationOnce(() => new Promise((_, reject) => (answer = reject)));
    await vi.advanceTimersByTimeAsync(1000);
    b.noteOpened.mockRejectedValueOnce({ ...STALE, current_hash: "h7" });
    await later(800);
    expect(b.requestExternalDiff).toHaveBeenCalledTimes(2);
    return { h, b, answer: (refusal: unknown) => answer(refusal) };
  }

  it("a late failure for the note before leaves this note's retry where it was", async () => {
    const { h, b, answer } = await askingAgain();
    h.view.dispatch({ changes: { from: 3, to: 4 } });
    await h.api.loadNote("two", "b.md", "h0");
    await tick();
    await vi.advanceTimersByTimeAsync(900);
    const calls = b.noteOpened.mock.calls.length;
    answer(IO);
    await tick();
    await vi.advanceTimersByTimeAsync(900);
    expect(b.noteOpened.mock.calls.length).toBe(calls + 1);
    expect(b.noteOpened.mock.calls.at(-1)![0]).toMatchObject({ path: "b.md" });
  });

  it("*the disk matches again* is followed by the registration", async () => {
    const { b, answer } = await askingAgain();
    b.savePatch.mockRejectedValue(IO);
    b.noteOpened.mockResolvedValueOnce(undefined);
    answer({ ...STALE, current_hash: "h0" });
    await tick();
    await later(20_000);
    expect(b.noteOpened).toHaveBeenCalledTimes(3);
  });
});
