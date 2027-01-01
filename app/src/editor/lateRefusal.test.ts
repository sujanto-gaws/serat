// Task #456 (NFR-REL-01, US-03; review S1): *Keep mine* refused after another note took the editor's place says
// nothing on that note, neither a conflict of its own nor "could not read" on the one it has.

import { undo } from "@codemirror/commands";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { changed, deferred, harness, IO, STALE, tick } from "@/editor/switchHarness";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

async function leftWhileKeeping() {
  const rebase = deferred<never[]>();
  const h = harness({
    requestExternalDiff: vi.fn().mockResolvedValue(null),
    readFile: vi.fn().mockResolvedValue({ path: "a.md", text: "Xone", hash: "h1", mtime_ms: 0, bytes: 0 }),
    rebaseBuffer: vi.fn().mockReturnValueOnce(rebase.promise).mockResolvedValue([]),
  });
  await h.open("one");
  h.type("!", 0);
  await h.external(changed("h1", "h0", 0, "X"));
  await h.click("keep-mine");
  undo(h.view);
  await h.api.loadNote("bee", "b.md", "h0");
  await tick();
  expect(h.api.getText()).toBe("bee");
  return { h, rebase };
}
const card = (h: ReturnType<typeof harness>) => h.wrapper.find('[data-testid="external-conflict"]');

describe("a refusal that arrives for a note no longer in the editor", () => {
  it("as stale: no conflict on the next note", async () => {
    const { h, rebase } = await leftWhileKeeping();
    rebase.reject(STALE);
    await tick();
    expect(card(h).exists()).toBe(false);
    expect(h.api.switchRefusal()).toBeNull();
  });

  it("for another reason: nothing said on the next note's own conflict", async () => {
    const { h, rebase } = await leftWhileKeeping();
    h.type("?", 0);
    await h.external({ ...changed("h2", "h0", 0, "Y"), path: "b.md" } as ReturnType<typeof changed>);
    expect(card(h).exists()).toBe(true);
    rebase.reject(IO);
    await tick();
    expect(h.wrapper.find('[data-testid="external-read-failed"]').text()).toBe("");
  });
});
