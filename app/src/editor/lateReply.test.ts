// Task #454 (NFR-REL-01, C-04; ADR-0008): a write's reply that arrives after the difference answering the next
// write. The conflict then holds edits against a base that has moved, and their positions must not be used.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { deferred, harness, written } from "@/editor/switchHarness";
import type { ExternalChange } from "@/ipc/generated/ExternalChange";
import type { FileWritten } from "@/ipc/generated/FileWritten";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

const DISK = "X\none\ntwo\nend";
const at = { line: 0, col: 0 };
/** What turns the base "h0" into the disk's text: answered before the first recreation is. */
const againstOldBase: ExternalChange = {
  kind: "changed",
  vault_id: "vA",
  path: "a.md",
  base_hash: "h0",
  new_hash: "h1",
  edits: [{ from: at, to: at, insert: "X\n" }],
  whole: false,
};

/** A deleted note saved twice: the second write is refused as stale and its difference is answered first, then the
 * first write's reply moves the base to the disk's text. */
async function lateReply() {
  const first = deferred<FileWritten>();
  const diff = vi.fn().mockResolvedValueOnce(againstOldBase);
  const h = harness({
    writeFile: vi
      .fn()
      .mockReturnValueOnce(first.promise)
      .mockRejectedValue({ kind: "stale_hash", path: "a.md", current_hash: "h1" }),
    requestExternalDiff: diff,
    readFile: vi.fn().mockResolvedValue({ path: "a.md", text: DISK, hash: "h1", mtime_ms: 0 }),
    savePatch: vi.fn(async () => written("h2")),
  });
  await h.open("one\ntwo\nend");
  h.type("X\n", 0);
  await h.external({ kind: "deleted", path: "a.md", vault_id: "vA" });
  const save = () => (h.wrapper.vm as unknown as { triggerSave(): Promise<unknown> }).triggerSave();
  void save();
  void save();
  await vi.advanceTimersByTimeAsync(0);
  first.resolve(written("h1"));
  await vi.advanceTimersByTimeAsync(0);
  expect(h.wrapper.find('[data-testid="external-conflict"]').exists()).toBe(true);
  return { h, diff };
}

describe("edits answered for a base that has moved since", () => {
  it("*Keep mine* keeps the note on the disk's text: the next save patches the right line", async () => {
    const { h } = await lateReply();
    await h.click("keep-mine");
    h.type("!", 5);
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.api.getText()).toBe("X\none!\ntwo\nend");
    expect(vi.mocked(h.ipc.savePatch).mock.calls.at(-1)![0].patches).toEqual([
      { from: { line: 1, col: 3 }, to: { line: 1, col: 3 }, insert: "!" },
    ]);
  });

  it("*Take theirs* takes the disk's text", async () => {
    const { h } = await lateReply();
    await h.click("take-theirs");
    expect(h.api.getText()).toBe(DISK);
  });

  it("*Compare* shows the disk's text when the difference cannot be asked for again", async () => {
    const { h, diff } = await lateReply();
    diff.mockRejectedValue({ kind: "io", path: "a.md", message: "x" });
    await h.click("compare");
    expect(h.wrapper.findAll('[data-testid="compare-disk"] .ln').map((l) => l.text())).toEqual(DISK.split("\n"));
  });
});
