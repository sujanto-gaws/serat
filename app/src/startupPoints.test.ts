// TC-246 / TC-247, the front end's part (task #219, architecture §3.4; NFR-PRF-01, US-35). The delays and the count
// of calls are looked at on the built bundle in bench/editor-latency/tests/startup-points.spec.ts.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { afterEach, describe, expect, it, vi } from "vitest";

const here = dirname(fileURLToPath(import.meta.url));

afterEach(() => {
  vi.restoreAllMocks();
  vi.doUnmock("./App.vue");
  vi.resetModules();
  document.body.innerHTML = "";
});

describe("the page's start-up points", () => {
  it("main.ts takes entry, modules and mount, in that order", async () => {
    vi.resetModules();
    let clock = 0;
    vi.spyOn(performance, "now").mockImplementation(() => (clock += 1));
    const seen: string[] = [];
    vi.doMock("./App.vue", async () => {
      const { takenPoints } = await import("./startupPoints");
      seen.push(Object.keys(takenPoints()).join()); // while the modules are evaluated
      const { defineComponent, h } = await import("vue");
      return {
        default: defineComponent({
          setup() {
            seen.push(Object.keys(takenPoints()).join()); // while mounting
            return () => h("div");
          },
        }),
      };
    });
    document.body.innerHTML = '<div id="app"></div>';
    await import("./main");
    const { takenPoints } = await import("./startupPoints");
    const points = takenPoints();

    expect(seen).toEqual(["entryRunMs", "entryRunMs,modulesRunMs"]);
    expect(points.entryRunMs).toBeLessThan(points.modulesRunMs!);
    expect(points.modulesRunMs).toBeLessThan(points.mountedMs!);
  }, 30_000);

  it("a point keeps its first value", async () => {
    vi.resetModules();
    let clock = 0;
    vi.spyOn(performance, "now").mockImplementation(() => (clock += 1));
    const { takePoint, takenPoints } = await import("./startupPoints");
    takePoint("mountedMs");
    takePoint("mountedMs");
    expect(takenPoints()).toEqual({ entryRunMs: 1, mountedMs: 2 });
  });

  it("the module is imported first and imports nothing, in the source and in the bundle", () => {
    const main = readFileSync(join(here, "main.ts"), "utf8");
    expect(main.match(/^import .*$/m)![0]).toContain('"./startupPoints"');
    expect(readFileSync(join(here, "startupPoints.ts"), "utf8")).not.toMatch(/^\s*import\b/m);
    const bundle = readFileSync(join(here, "../../crates/serat-app/webview/boot.js"), "utf8");
    const entry = bundle.indexOf('("entryRunMs")');
    expect(entry).toBeGreaterThan(-1);
    expect(entry).toBeLessThan(bundle.indexOf("[object Map]")); // Vue's runtime, the first of the others
  });

  it("the page reads its clock eight times for the points of one start", async () => {
    vi.resetModules();
    // Readings are told from others by the file that asks: the three that hold the points.
    const holds = /[\\/]src[\\/](startupPoints\.ts|startup\.ts|tree[\\/]FileTree\.vue)/;
    const readers: string[] = [];
    let clock = 0;
    vi.spyOn(performance, "now").mockImplementation(() => {
      // The direct caller only: Vue and jsdom read the clock too, under these files' own frames.
      const caller = new Error()
        .stack!.split("\n")
        .slice(1)
        .find((line) => !line.includes(".test.ts") && !/node_modules[\\/](@vitest|vitest|tinyspy)[\\/]/.test(line));
      const held = caller ? holds.exec(caller) : null;
      if (held) readers.push(held[1]);
      return (clock += 1);
    });
    vi.doMock("./App.vue", async () => {
      const { defineComponent, h } = await import("vue");
      return { default: defineComponent({ render: () => h("div") }) };
    });
    vi.doMock("@/ipc/client", () => ({ markFirstPaint: async () => 1, markVaultUsable: async () => 1, readFile: async () => null }));
    document.body.innerHTML = '<div id="app"></div>';
    await import("./main"); // entry_run, modules_run, mounted

    const { createPinia, setActivePinia } = await import("pinia");
    setActivePinia(createPinia());
    const { useVaultStore } = await import("./stores/vault");
    const { schedulePaintMark } = await import("./startup");
    await schedulePaintMark(useVaultStore()); // frame_1, frame_2, paint_sent

    const { mount, flushPromises } = await import("@vue/test-utils");
    const { default: FileTree } = await import("./tree/FileTree.vue");
    let push: (message: unknown) => void = () => undefined;
    const ipc = {
      openTree: async (onMessage: (message: unknown) => void) => void (push = onMessage),
      markTree: vi.fn(async () => undefined),
      onIndexChanged: async () => () => undefined,
    };
    const tree = mount(FileTree, { props: { ipc: ipc as never } });
    await flushPromises();
    push({ kind: "listing", dir: "", entries: [{ name: "a.md", kind: "note", sidecar: false }] });
    await vi.waitFor(() => expect(ipc.markTree).toHaveBeenCalled()); // root_applied, tree_sent
    tree.unmount();
    vi.doUnmock("@/ipc/client");

    const perFile: Record<string, number> = {};
    for (const file of readers) perFile[file.replace("\\", "/")] = (perFile[file.replace("\\", "/")] ?? 0) + 1;
    expect(perFile).toEqual({ "startupPoints.ts": 3, "startup.ts": 3, "tree/FileTree.vue": 2 });
  }, 30_000);

  it("reports what the marks of one start cost", async () => {
    // A report, not a limit: a time on a shared machine fails without a change in the code.
    vi.resetModules();
    const { takePoint, takenPoints } = await import("./startupPoints");
    const rounds = 2000;
    const started = performance.now();
    let kept = 0;
    for (let i = 0; i < rounds; i += 1) {
      takePoint("modulesRunMs");
      takePoint("mountedMs");
      // The frames, the send and the tree's two: five more readings, and the two argument objects.
      const paint = { ...takenPoints(), timeOriginMs: performance.timeOrigin, frame1Ms: performance.now(), frame2Ms: performance.now(), paintSentMs: performance.now() };
      const tree = { root_applied_ms: performance.now(), sent_ms: performance.now() };
      kept += paint.paintSentMs <= tree.sent_ms ? 1 : 0;
    }
    expect(kept).toBe(rounds);
    console.log(`start-up points: ${((performance.now() - started) / rounds).toFixed(4)} ms per start`);
  });
});
