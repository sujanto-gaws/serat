// The start screen over a remembered folder launch left alone (ui/screens/start-screen.md; task #464;
// FR-VLT-01, NFR-REL-01, NFR-USE-01, US-01; architecture 3.4 gap a, test 10).

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Handler = (event: { payload: unknown }) => void;
const handlers = new Map<string, Handler>();
const calls: string[] = [];
let lastImpl: () => Promise<unknown>;
let chooseImpl: () => Promise<unknown>;
let statusImpl: () => Promise<unknown>;

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, args?: unknown) => {
    calls.push(cmd);
    if (cmd === "open_last_vault") {
      expect(args).toBeUndefined(); // the page sends no path
      return lastImpl();
    }
    if (cmd === "choose_vault") return chooseImpl();
    if (cmd === "index_status") return statusImpl();
    return new Promise(() => {});
  }),
  Channel: class {
    onmessage: unknown = null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: Handler) => {
    handlers.set(name, handler);
    return Promise.resolve(() => undefined);
  }),
}));
vi.mock("@/startup", () => ({
  schedulePaintMark: vi.fn(() => new Promise<number | null>(() => {})),
  hydrateBuffer: vi.fn(() => new Promise<void>(() => {})),
}));

const { default: App } = await import("./App.vue");

const LEFT = "/media/usb/notes";
const OPENED = { root: LEFT, vault_id: "A", index: { kind: "opening" } };
const NO_VAULT = { vault_id: "", state: { kind: "opening" } };
const EMPTY = "The folder is still empty or cannot be found.";

const mounted: VueWrapper[] = [];
beforeEach(() => {
  handlers.clear();
  calls.length = 0;
  lastImpl = () => Promise.resolve(null);
  chooseImpl = () => Promise.resolve(null);
  statusImpl = () => Promise.resolve(NO_VAULT);
  window.__SERAT_BOOT__ = { vault_left: LEFT, open: null, exit_after_ready: false } as never;
  vi.stubGlobal("requestAnimationFrame", () => 0);
});
afterEach(() => {
  for (const w of mounted.splice(0)) w.unmount();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

/** One load of the page. A second call after `unload` is a reload: `sessionStorage` and `BootInfo` stay. */
async function load(): Promise<VueWrapper> {
  const wrapper = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body });
  mounted.push(wrapper);
  await flushPromises();
  return wrapper;
}
function unload(): void {
  mounted.pop()!.unmount();
  document.body.innerHTML = "";
}
const at = (w: VueWrapper, id: string) => w.find(`[data-testid="${id}"]`);
const press = async (w: VueWrapper, id: string) => {
  await at(w, id).trigger("click");
  await flushPromises();
};

describe("launch left the remembered folder", () => {
  it("says so with the path, starts on Try again, and describes that button", async () => {
    const w = await load();
    expect(w.get("h2").text()).toBe("Your last vault was not opened");
    expect(at(w, "vault-left-path").get("bdi").text()).toBe(LEFT);
    expect(at(w, "vault-left-said").text()).toBe("");
    expect(at(w, "vault-left-said").attributes("role")).toBe("status");
    const retry = at(w, "vault-left-retry");
    expect(retry.text()).toBe("Try again");
    expect(document.activeElement).toBe(retry.element);
    const described = retry.attributes("aria-describedby")!.split(" ");
    expect(described.map((id) => document.getElementById(id)?.tagName)).toEqual(["H2", "P", "P"]);
    expect(at(w, "no-vault-open").text()).toBe("Open vault…");
    expect(calls).not.toContain("open_last_vault"); // nothing tries by itself
  });

  it("shows control and bidi characters of the path as escapes", async () => {
    window.__SERAT_BOOT__ = { vault_left: "/m/a\u202Eb", open: null, exit_after_ready: false } as never;
    const w = await load();
    expect(at(w, "vault-left-path").text()).toBe("/m/a\u27E8U+202E\u27E9b");
  });

  it("is the plain screen when nothing was left", async () => {
    window.__SERAT_BOOT__ = { open: null, exit_after_ready: false } as never;
    const w = await load();
    expect(at(w, "no-vault").text()).toContain("No vault open");
    expect(at(w, "vault-left").exists()).toBe(false);
  });
});

describe("Try again", () => {
  it("reads Checking, is aria-disabled and keeps focus; presses meanwhile ask once; None says still empty", async () => {
    let answer!: (v: unknown) => void;
    lastImpl = () => new Promise((r) => (answer = r));
    const w = await load();
    await press(w, "vault-left-retry");
    const retry = at(w, "vault-left-retry");
    expect(retry.text()).toBe("Checking…");
    expect(retry.attributes("aria-disabled")).toBe("true");
    expect(retry.attributes("disabled")).toBeUndefined();
    expect(document.activeElement).toBe(retry.element);
    await press(w, "vault-left-retry");
    expect(calls.filter((c) => c === "open_last_vault")).toHaveLength(1);
    answer(null);
    await flushPromises();
    expect(retry.text()).toBe("Try again");
    expect(retry.attributes("aria-disabled")).toBeUndefined();
    expect(at(w, "vault-left-said").text()).toBe(EMPTY);

    // The next press empties the line, so that the same words are announced again.
    await press(w, "vault-left-retry");
    expect(at(w, "vault-left-said").text()).toBe("");
    answer(null);
    await flushPromises();
    expect(at(w, "vault-left-said").text()).toBe(EMPTY);
  });

  it("opens the vault and reads its tree", async () => {
    lastImpl = () => Promise.resolve(OPENED);
    const w = await load();
    calls.length = 0;
    await press(w, "vault-left-retry");
    expect(at(w, "no-vault").exists()).toBe(false);
    expect(calls).toContain("open_tree");
  });

  it("leaves Open vault… usable while it checks, and says nothing of a None once a vault is open", async () => {
    let answer!: (v: unknown) => void;
    lastImpl = () => new Promise((r) => (answer = r));
    chooseImpl = () => Promise.resolve({ ...OPENED, root: "/other", vault_id: "B" });
    const w = await load();
    await press(w, "vault-left-retry");
    await press(w, "no-vault-open");
    expect(calls).toContain("choose_vault");
    expect(at(w, "no-vault").exists()).toBe(false);
    answer(null);
    await flushPromises();
    expect(w.text()).not.toContain(EMPTY);
    expect(at(w, "no-vault").exists()).toBe(false);
  });

  it("reports a failed open as any failed open, and the screen is then the plain one", async () => {
    lastImpl = () => {
      handlers.get("vault://opened")!({ payload: OPENED });
      return Promise.reject({ kind: "vault_not_found", path: LEFT });
    };
    const w = await load();
    await press(w, "vault-left-retry");
    expect(at(w, "no-vault").text()).toContain("No vault open");
    expect(at(w, "vault-left").exists()).toBe(false);
    expect(w.text()).toContain("could not open the vault");
  });
});

// Test 10 of the ruling: `BootInfo` says `vault_left` again at every load.
describe("after a reload", () => {
  it("shows the plain screen once a vault has been open in the window", async () => {
    lastImpl = () => Promise.resolve(OPENED);
    const first = await load();
    await press(first, "vault-left-retry");
    unload();
    const w = await load(); // the vault has been closed again: index_status names none
    expect(at(w, "no-vault").text()).toContain("No vault open");
    expect(at(w, "vault-left").exists()).toBe(false);
  });

  it("shows no start screen over a vault that is open, before or after index_status answers", async () => {
    lastImpl = () => Promise.resolve(OPENED);
    const first = await load();
    await press(first, "vault-left-retry");
    unload();
    let answer!: (v: unknown) => void;
    statusImpl = () => new Promise((r) => (answer = r));
    const w = await load();
    expect(at(w, "no-vault").exists()).toBe(false);
    answer({ vault_id: "A", root: LEFT, state: { kind: "opening" } });
    await flushPromises();
    expect(at(w, "no-vault").exists()).toBe(false);
  });

  it("without usable storage goes by this load, and still shows nothing over an open vault", async () => {
    const refuse = () => {
      throw new DOMException("denied", "SecurityError");
    };
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(refuse);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(refuse);
    let answer!: (v: unknown) => void;
    statusImpl = () => new Promise((r) => (answer = r));
    const w = await load();
    expect(at(w, "no-vault").exists()).toBe(false);
    answer({ vault_id: "A", root: LEFT, state: { kind: "opening" } });
    await flushPromises();
    expect(at(w, "no-vault").exists()).toBe(false);
  });

  it("shows the screen when index_status fails", async () => {
    statusImpl = () => Promise.reject(new Error("no"));
    const w = await load();
    expect(at(w, "vault-left").exists()).toBe(true);
  });
});
