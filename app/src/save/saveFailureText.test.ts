// The reason a failed save gives (#374; FR-EDT-01, NFR-USE; file names by NFR-SEC-06): plain words for
// every kind of the generated `IpcError`, never its data.

import { describe, expect, it } from "vitest";

import type { IpcError } from "@/ipc/generated/IpcError";
import { saveErrorReason } from "@/save/saveFailureText";

const CASES: Array<[IpcError, string]> = [
  [{ kind: "io", path: "a.md", message: "No space left on device (os error 28)" }, "No space left on device"],
  [{ kind: "io", path: "a.md", message: "Permission denied (os error 13)" }, "Permission denied"],
  [{ kind: "io", path: "a.md", message: "" }, "the disk refused the write"],
  [{ kind: "vault_not_found", path: "/v" }, "the vault folder could not be reached"],
  [{ kind: "path_escapes_vault", path: "../a.md" }, "the note's path leads outside the vault"],
  [{ kind: "not_local", path: "a.md" }, "the note is stored online only"],
  [{ kind: "not_found", path: "a.md" }, "the note is no longer there"],
  [{ kind: "not_writable", path: "a.pdf" }, "this file cannot be written"],
  [{ kind: "not_utf8", path: "a.md" }, "the file is not UTF-8 text"],
  [{ kind: "stale_hash", path: "a.md", current_hash: "x" }, "the file changed on disk"],
  [{ kind: "invalid_patch", path: "a.md", message: "ranges overlap" }, "Serat could not prepare the save"],
  [{ kind: "malformed_hash", value: "zz" }, "Serat could not prepare the save"],
  [{ kind: "types_updating", message: "x" }, "the save failed"],
];

describe("the reason a save failed", () => {
  it.each(CASES)("%j", (error, words) => expect(saveErrorReason(error)).toBe(words));

  it.each(["command save_patch not found", new Error("x"), null])("says only that it failed for %s", (error) => {
    expect(saveErrorReason(error)).toBe("the save failed");
  });

  it("shows control and direction characters of a path in the system's message as codes", () => {
    const error: IpcError = { kind: "io", path: "a.md", message: "cannot replace notes/\u202Efdp.md\n\u0007" };
    expect(saveErrorReason(error)).toBe("cannot replace notes/\u27E8U+202E\u27E9fdp.md\u27E8U+000A\u27E9\u27E8U+0007\u27E9");
  });
});
