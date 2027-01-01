// What the editor column says when no vault is open (docs/03-design/ui/screens/start-screen.md; task #464;
// FR-VLT-01, NFR-REL-01, NFR-USE-01, US-01; architecture 3.4, gap a).

/** `left`: launch left the remembered folder alone, because it is empty or cannot be found. #468 adds a
 * another kind here, for a folder that is still being opened. `checking`: `index_status` has not yet said which
 * vault is open, and has not for `CHECKING_AFTER_MS`. */
export type StartState = { kind: "plain" } | { kind: "checking" } | { kind: "left"; path: string };

/** How long the column stays empty for the answer before the page says that it is waiting. */
export const CHECKING_AFTER_MS = 1000;
export const CHECKING = "Checking which vault is open…";

export const STILL_EMPTY = "The folder is still empty or cannot be found.";

/** `BootInfo` is fixed when the window is built and is read again at every load, so the page has to keep for
 * itself that a vault has been open in this window. */
const HAD_VAULT_KEY = "serat.had-vault";

/** False also where the storage cannot be used: the page then goes by this load alone. */
export function readHadVault(): boolean {
  try {
    return window.sessionStorage.getItem(HAD_VAULT_KEY) !== null;
  } catch {
    return false;
  }
}

export function noteHadVault(): void {
  try {
    window.sessionStorage.setItem(HAD_VAULT_KEY, "1");
  } catch {
    // Kept for this load alone, by the caller.
  }
}
