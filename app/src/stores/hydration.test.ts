// The hydration store (ADR-0018 Amendment 1; FR-VLT-12, US-43).

import { createPinia, setActivePinia } from "pinia";
import { beforeEach, describe, expect, it, vi } from "vitest";

const calls: Array<[string, string]> = [];
const pending: Array<(v: unknown) => void> = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: { args: { path: string } }) => {
    calls.push([cmd, raw.args.path]);
    return cmd === "hydrate" ? new Promise((resolve) => pending.push(resolve)) : Promise.resolve();
  }),
}));

const { useHydrationStore } = await import("./hydration");

beforeEach(() => {
  setActivePinia(createPinia());
  calls.length = 0;
  pending.length = 0;
});

describe("hydration store", () => {
  it("replacing the pane cancels the download, whose late answer resolves false", async () => {
    const store = useHydrationStore();
    const first = store.download("a.md");
    expect(await store.download("a.md")).toBe(false); // already in flight
    const second = store.download("b.md", 10);
    pending[0]({ size: 1 });
    expect(await first).toBe(false);
    expect(store.pane).toMatchObject({ path: "b.md", phase: "downloading", total: 10 });
    store.progress({ vault_id: "v", path: "a.md", bytes_so_far: 5, done: false });
    expect(store.pane?.bytes).toBe(0);
    pending[1]({ size: 10 });
    expect(await second).toBe(true);
    expect(calls).toEqual([["hydrate", "a.md"], ["hydrate_cancel", "a.md"], ["hydrate", "b.md"]]);
  });

  it("offer and reset send no hydrate", () => {
    const store = useHydrationStore();
    store.offer("a.md");
    store.cancel();
    store.reset();
    expect(calls).toEqual([]);
  });
});
