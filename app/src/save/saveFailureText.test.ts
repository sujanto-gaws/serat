// The reason a failed save gives (#374; FR-EDT-01, NFR-USE-02; file names by NFR-SEC-06): plain words for
// every kind of the generated `IpcError`, never its data.

import { describe, expect, it } from "vitest";

import type { IpcError } from "@/ipc/generated/IpcError";
import { saveErrorReason, saveSystemMessage } from "@/save/saveFailureText";

const io = (message: string): IpcError => ({ kind: "io", path: "a.md", message });

const CASES: Array<[IpcError, string]> = [
  [io("No space left on device (os error 28)"), "the system would not write the file"],
  [{ kind: "vault_not_found", path: "/v" }, "no vault is open"],
  [{ kind: "path_escapes_vault", path: "../a.md" }, "this path is not allowed in the vault"],
  [{ kind: "not_local", path: "a.md" }, "the note is stored online only"],
  [{ kind: "not_found", path: "a.md" }, "the note is no longer there"],
  [{ kind: "not_writable", path: "a.pdf" }, "Serat does not write this kind of file"],
  [{ kind: "not_utf8", path: "a.md" }, "the file is not UTF-8 text"],
  [{ kind: "stale_hash", path: "a.md", current_hash: "x" }, "the file changed on disk"],
  [{ kind: "invalid_patch", path: "a.md", message: "ranges overlap" }, "Serat could not prepare the save"],
  [{ kind: "malformed_hash", value: "zz" }, "Serat could not prepare the save"],
  [{ kind: "types_updating", message: "x" }, "an unexpected error"],
];

describe("the reason a save failed", () => {
  it.each(CASES)("%j", (error, words) => expect(saveErrorReason(error)).toBe(words));

  it.each(["command save_patch not found", new Error("x"), null])("is an unexpected error for %s", (error) => {
    expect(saveErrorReason(error)).toBe("an unexpected error");
    expect(saveSystemMessage(error)).toBeNull();
  });
});

describe("the system's message", () => {
  it("is kept whole for an I/O failure, and only for one", () => {
    expect(saveSystemMessage(io("No space left on device (os error 28)"))).toBe("No space left on device (os error 28)");
    expect(saveSystemMessage(io(""))).toBeNull();
    expect(saveSystemMessage({ kind: "invalid_patch", path: "a.md", message: "ranges overlap" })).toBeNull();
  });

  it("shows control and direction characters of a path in it as codes", () => {
    expect(saveSystemMessage(io("cannot replace notes/\u202Efdp.md\n\u0007"))).toBe(
      "cannot replace notes/\u27E8U+202E\u27E9fdp.md\u27E8U+000A\u27E9\u27E8U+0007\u27E9",
    );
  });
});
