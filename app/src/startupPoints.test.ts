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

  it("the marks of one start cost under 0.2 ms", async () => {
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
    expect((performance.now() - started) / rounds).toBeLessThan(0.2);
  });
});
