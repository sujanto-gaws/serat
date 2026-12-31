import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { beforeEach, describe, expect, it, vi } from "vitest";

import { assetUrl, noteWarnings, typeRegistry } from "./client";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke,
}));

/**
 * The IPC surface against the ACL that admits it (#125, F-467, ADR-0012).
 *
 * `crates/serat-app/capabilities/default.json` grants the webview five commands and
 * withholds `open_vault`, and its own justification is that the front end invokes
 * exactly those five. That justification was written about the hand-authored static
 * shell; since #98 the same directory is Vite output, and #102 could only verify it
 * by reading the *shipped bundle*. Until this file, the property held by Rollup
 * dropping an uncalled export — a bundler's optimisation standing in for an
 * assertion — and the first caller of a withheld command would have learned about
 * the ACL from a runtime denial (F-467).
 *
 * So this compares the two lists directly, at authoring time, in both directions:
 *
 *   * a wrapper for a command that is not granted is a runtime denial waiting for
 *     its first caller;
 *   * a grant with no wrapper is surface the ADR says should not be open — the
 *     capability's description claims the set is what the webview *actually*
 *     invokes, so an unused grant makes that description false.
 *
 * It reads the capability file rather than restating its contents, because a copy of
 * a list in a second place is a thing that goes stale silently. If the ACL and this
 * front end are meant to diverge, that is an ADR-0012 decision and this test is where
 * it gets recorded.
 *
 * Reading both files off disk is deliberate, and worth a clause because a reader
 * arriving from F-470 will pause at it. F-470's hazard is a check that reads a *file*
 * while the behaviour it judges lives in a compiled copy — there, the file is the
 * stale thing. Here the source *is* the subject: the claim is about what this front
 * end is written to invoke, so reading anything downstream of the bundler would be
 * reading the wrong artefact. F-470's own discriminator — does the observer read the
 * file that was mutated, or a compiled copy of it? — comes out on the safe side.
 */
describe("the IPC client stays inside ADR-0012's grant", () => {
  const here = dirname(fileURLToPath(import.meta.url));
  const clientSource = readFileSync(join(here, "client.ts"), "utf8");
  const capabilityPath = join(here, "..", "..", "..", "crates", "serat-app", "capabilities", "default.json");

  /** Command names as this file's wrappers actually pass them to `invoke`. */
  function invokedCommands(): string[] {
    return [...clientSource.matchAll(/invoke\(\s*"([a-z_]+)"/g)].map((match) => match[1]).sort();
  }

  /**
   * Tauri names an app-command permission `allow-<command-with-dashes>`; everything
   * else (`core:default`, plugin permissions like `opener:allow-open-url`) is not a
   * command grant. A permission is either a bare string or an object form
   * `{ identifier, allow?, deny? }` (scoped grants); both are read by identifier.
   */
  function grantedCommands(): string[] {
    const capability = JSON.parse(readFileSync(capabilityPath, "utf8")) as {
      permissions: Array<string | { identifier: string }>;
    };
    return capability.permissions
      .map((permission) => (typeof permission === "string" ? permission : permission.identifier))
      .filter((identifier) => identifier.startsWith("allow-"))
      .map((identifier) => identifier.slice("allow-".length).replaceAll("-", "_"))
      .sort();
  }

  it("reads a capability file that actually grants something", () => {
    // Without this, a moved or renamed capability file would make the comparison
    // below "no wrappers, no grants" and pass over nothing.
    expect(grantedCommands().length).toBeGreaterThan(0);
    expect(invokedCommands().length).toBeGreaterThan(0);
  });

  it("invokes no command the capability withholds", () => {
    const ungranted = invokedCommands().filter((command) => !grantedCommands().includes(command));
    expect(
      ungranted,
      `app/src/ipc/client.ts wraps ${ungranted.join(", ")}, which ADR-0012's capability ` +
        `does not grant. The first caller gets a runtime ACL denial, not a compile error — ` +
        `that is F-467, and it is why the openVault wrapper was deleted rather than kept ` +
        `with a comment. Widening the grant is a threat-model decision, not a convenience.`,
    ).toEqual([]);
  });

  it("leaves no granted command without a caller", () => {
    const unused = grantedCommands().filter((command) => !invokedCommands().includes(command));
    expect(
      unused,
      `the capability grants ${unused.join(", ")} and nothing in app/src/ipc/client.ts ` +
        `invokes it. Add the wrapper or drop the grant — an unused grant is a widening ` +
        `that has already happened with nobody having decided it, and it makes the ` +
        `capability's own description ("the five commands the front end actually invokes") ` +
        `false. If the front end really does reach this command another way, that route is ` +
        `outside the declared IPC surface and is the thing to fix (ADR-0012, F-467).`,
    ).toEqual([]);
  });

  it("names open_vault nowhere but the note explaining its absence", () => {
    // The specific instance F-467 filed, pinned so it cannot come back quietly as a
    // wrapper: the note above the wrappers may discuss it, an invoke may not.
    expect(clientSource).not.toMatch(/invoke\(\s*"open_vault"/);
  });

  it("wraps both asset commands (FR-BIN-01, ADR-0017) and both are granted", () => {
    expect(invokedCommands()).toEqual(expect.arrayContaining(["asset_info", "read_asset_range"]));
    expect(grantedCommands()).toEqual(expect.arrayContaining(["asset_info", "read_asset_range"]));
  });
});

describe("the declared type wrappers (FR-STR-01, US-09)", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("typeRegistry invokes type_registry with no arguments and passes the answer on", async () => {
    const answer = { kind: "ready", value: { types: [], truncated: false } };
    invoke.mockResolvedValue(answer);
    await expect(typeRegistry()).resolves.toBe(answer);
    expect(invoke.mock.calls).toEqual([["type_registry"]]);
  });

  it("noteWarnings wraps the path in args and passes on an unread note", async () => {
    const answer = { kind: "ready", value: null };
    invoke.mockResolvedValue(answer);
    await expect(noteWarnings({ path: "a/b.md" })).resolves.toBe(answer);
    expect(invoke.mock.calls).toEqual([["note_warnings", { args: { path: "a/b.md" } }]]);
  });

  it("noteWarnings rejects with the command's error", async () => {
    const error = { kind: "path_escapes_vault", path: "../x.md" };
    invoke.mockRejectedValue(error);
    await expect(noteWarnings({ path: "../x.md" })).rejects.toBe(error);
  });
});

describe("assetUrl (ADR-0017 steps 3-4: one decode, no collapsible segments)", () => {
  it("encodes reserved and non-ASCII characters per segment, both spellings", () => {
    expect(assetUrl("a b/100%/q?x#y\\z/caf\u00e9.png", false)).toBe(
      "serat-asset://localhost/a%20b/100%25/q%3Fx%23y%5Cz/caf%C3%A9.png",
    );
    expect(assetUrl("img/a.png", true)).toBe("http://serat-asset.localhost/img/a.png");
  });

  it("refuses dot, dot-dot and empty segments, which a URL parser would collapse", () => {
    for (const path of ["../a.png", "a/../b.png", "a/./b.png", "a//b.png", "/a.png", "a/.."]) {
      expect(() => assetUrl(path, false), path).toThrow();
      expect(() => assetUrl(path, true), path).toThrow();
    }
    expect(assetUrl("x..a/b..png", false)).toBe("serat-asset://localhost/x..a/b..png");
  });
});
