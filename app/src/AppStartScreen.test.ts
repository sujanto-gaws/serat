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
let failingEvent: string | null = null;
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: Handler) => {
    if (name === failingEvent) return Promise.reject(new Error("no subscription"));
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
  failingEvent = null;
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

const CHECKING = "Checking which vault is open…";
const tree = (w: VueWrapper) => w.get("#pane-tree").element;

describe("index_status takes long", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    window.__SERAT_BOOT__ = { vault_left: LEFT, open: null, exit_after_ready: false } as never;
  });
  afterEach(() => vi.useRealTimers());

  async function waiting(): Promise<{ w: VueWrapper; answer: (v: unknown) => void }> {
    let answer!: (v: unknown) => void;
    statusImpl = () => new Promise((r) => (answer = r));
    const w = await load();
    return { w, answer: (v) => answer(v) };
  }
  const pass = async (ms: number) => {
    await vi.advanceTimersByTimeAsync(ms);
    await flushPromises();
  };

  it("keeps the column empty for a second, then says so once, with Open vault… and no focus taken", async () => {
    const { w } = await waiting();
    await pass(900);
    expect(at(w, "no-vault").exists()).toBe(false);
    await pass(100);
    const status = at(w, "vault-checking");
    expect(status.attributes("role")).toBe("status");
    expect(status.text()).toBe(""); // there before it is filled
    await pass(100);
    expect(status.text()).toBe(CHECKING);
    expect(at(w, "no-vault").text()).not.toContain("No vault open");
    expect(at(w, "no-vault").text()).not.toContain(LEFT);
    expect(at(w, "no-vault-open").exists()).toBe(true);
    expect(document.activeElement).toBe(document.body);
  });

  it("then the screen of the answer stands and takes no focus", async () => {
    const { w, answer } = await waiting();
    await pass(1100);
    answer(NO_VAULT);
    await pass(0);
    expect(at(w, "vault-left").exists()).toBe(true);
    expect(document.activeElement).toBe(document.body);
  });

  it("keeps focus on Open vault… when the screen of the answer has its own", async () => {
    const { w, answer } = await waiting();
    await pass(1100);
    (at(w, "no-vault-open").element as HTMLElement).focus();
    answer(NO_VAULT);
    await pass(0);
    expect(document.activeElement).toBe(at(w, "no-vault-open").element);
  });

  it("is replaced by the open vault of the answer, and focus on the button goes to the file tree", async () => {
    const { w, answer } = await waiting();
    await pass(1100);
    (at(w, "no-vault-open").element as HTMLElement).focus();
    answer({ vault_id: "A", root: LEFT, state: { kind: "opening" } });
    await pass(50);
    expect(at(w, "no-vault").exists()).toBe(false);
    expect(tree(w).contains(document.activeElement)).toBe(true);
  });

  it("leaves focus that is elsewhere", async () => {
    const { w, answer } = await waiting();
    await pass(1100);
    const theme = at(w, "theme-switch").element as HTMLElement;
    theme.focus();
    answer({ vault_id: "A", root: LEFT, state: { kind: "opening" } });
    await pass(50);
    expect(document.activeElement).toBe(theme);
  });

  it("never answers: Open vault… opens, and a late answer does not undo it", async () => {
    for (const late of [NO_VAULT, { vault_id: "old", root: "/old", state: { kind: "opening" } }]) {
      window.sessionStorage.clear();
      chooseImpl = () => Promise.resolve({ ...OPENED, root: "/other", vault_id: "B" }); // no event yet
      const { w, answer } = await waiting();
      await pass(1100);
      (at(w, "no-vault-open").element as HTMLElement).focus();
      await press(w, "no-vault-open");
      await pass(50);
      expect(at(w, "no-vault").exists()).toBe(false);
      expect(tree(w).contains(document.activeElement)).toBe(true);
      answer(late);
      await pass(50);
      expect(at(w, "no-vault").exists()).toBe(false);
      expect(w.get("header").text()).toContain("/other");
      unload();
    }
  });

  it("never answers and the dialog is cancelled: the screen stays", async () => {
    const { w } = await waiting();
    await pass(1100);
    await press(w, "no-vault-open");
    await pass(100);
    expect(at(w, "vault-checking").text()).toBe(CHECKING);
  });

  it("never answers and the picked vault fails after it was announced: the plain screen", async () => {
    chooseImpl = () => {
      handlers.get("vault://opened")!({ payload: OPENED });
      return Promise.reject({ kind: "vault_not_found", path: LEFT });
    };
    const { w } = await waiting();
    await pass(1100);
    await press(w, "no-vault-open");
    await pass(100);
    expect(at(w, "no-vault").text()).toContain("No vault open");
    expect(at(w, "vault-checking").exists()).toBe(false);
  });
});

// After a reload an event may arrive before the answer, and it names the vault but not its folder.
it("adopts the vault of the answer when an index://status event came first", async () => {
  let answer!: (v: unknown) => void;
  statusImpl = () => new Promise((r) => (answer = r));
  const w = await load();
  handlers.get("index://status")!({ payload: { vault_id: "A", state: { kind: "opening" } } });
  await flushPromises();
  answer({ vault_id: "A", root: LEFT, state: { kind: "opening" } });
  await flushPromises();
  expect(at(w, "no-vault").exists()).toBe(false);
  expect(w.get("header").text()).toContain(LEFT);
});

// #479 (index-state-copy.md, "The strip with no vault open").
describe("the strip with no vault open", () => {
  const INDEX_SAYS = /Opening index|Search is|index:/;

  it.each([
    ["the plain screen", {}],
    ["the last vault left", { vault_left: LEFT }],
  ])("has no index state on %s, and keeps the theme control", async (_, boot) => {
    window.__SERAT_BOOT__ = { ...boot, open: null, exit_after_ready: false } as never;
    const w = await load();
    const strip = w.get("footer");
    expect(at(w, "index-state").exists()).toBe(false);
    expect(strip.find("#index-state-detail").exists()).toBe(false);
    expect(strip.text()).not.toMatch(INDEX_SAYS);
    expect(strip.html()).not.toContain("Opening index");
    expect(at(w, "theme-switch").exists()).toBe(true);
  });

  it("has it again with a vault", async () => {
    lastImpl = () => Promise.resolve(OPENED);
    const w = await load();
    await press(w, "vault-left-retry");
    expect(at(w, "index-state").text()).toBe("Opening index…");
  });

  it("drops what belonged to the vault when an open fails", async () => {
    window.__SERAT_BOOT__ = { vault: "/a", vault_id: "A", open: null, exit_after_ready: false } as never;
    statusImpl = () =>
      Promise.resolve({ vault_id: "A", root: "/a", state: { kind: "unavailable", message: "m", path: "p" }, refused_names: 2, not_local: 3 });
    chooseImpl = () => {
      handlers.get("vault://opened")!({ payload: { ...OPENED, vault_id: "B" } });
      return Promise.reject({ kind: "vault_not_found", path: LEFT });
    };
    const w = await load();
    expect(at(w, "index-off-toggle").exists()).toBe(true);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true }));
    await flushPromises();
    await w.get('[data-testid="command-palette"] input').setValue("Open vault");
    await w.get('[data-testid="command-palette"] input').trigger("keydown", { key: "Enter" });
    await flushPromises();
    const strip = w.get("footer");
    expect(at(w, "index-off-toggle").exists()).toBe(false);
    expect(at(w, "index-state").exists()).toBe(false);
    expect(strip.text()).not.toMatch(/names? not shown|online only|Opening index|Search is/);
    expect(strip.text()).toContain("could not open the vault");
    expect(at(w, "index-live").text()).toBe("");
  });
});

// The review of af89073 (#464).
describe("after the review", () => {
  const A = { vault_id: "A", root: LEFT, state: { kind: "opening" } };
  const REFUSED = { kind: "vault_not_found", path: "/gone" };
  const onTree = (w: VueWrapper) => w.get("#pane-tree").element.contains(document.activeElement);

  it("shows the remembered folder when subscribing to index://status fails", async () => {
    failingEvent = "index://status";
    const w = await load();
    expect(calls).toContain("index_status");
    expect(at(w, "vault-left").exists()).toBe(true);
  });

  it("asks again when an event names the vault after index_status said none", async () => {
    let answer: unknown = NO_VAULT;
    statusImpl = () => Promise.resolve(answer);
    const w = await load();
    expect(at(w, "vault-left").exists()).toBe(true);
    answer = A;
    calls.length = 0;
    handlers.get("index://status")!({ payload: { vault_id: "A", state: { kind: "opening" } } });
    await flushPromises();
    expect(at(w, "no-vault").exists()).toBe(false);
    expect(calls).toContain("open_tree");
    expect(w.get("header").text()).toContain(LEFT);
  });

  it.each(["try", "status"])("keeps the vault that came behind the dialog when the pick is refused (%s)", async (how) => {
    let tried!: (v: unknown) => void;
    let refuse!: (v: unknown) => void;
    let status!: (v: unknown) => void;
    lastImpl = () => new Promise((r) => (tried = r));
    chooseImpl = () => new Promise((_, r) => (refuse = r));
    if (how === "status") {
      window.sessionStorage.setItem("serat.had-vault", "1");
      statusImpl = () => new Promise((r) => (status = r));
      vi.useFakeTimers();
    }
    const w = await load();
    if (how === "try") await press(w, "vault-left-retry");
    else await vi.advanceTimersByTimeAsync(1100);
    await press(w, "no-vault-open");
    if (how === "try") tried(OPENED);
    else status(A);
    await flushPromises();
    refuse(REFUSED);
    await flushPromises();
    vi.useRealTimers();
    expect(at(w, "no-vault").exists()).toBe(false);
    expect(w.get("header").text()).toContain(LEFT);
  });

  it("leaves a Try again answer that arrives after a picked vault", async () => {
    let tried!: (v: unknown) => void;
    lastImpl = () => new Promise((r) => (tried = r));
    chooseImpl = () => Promise.resolve({ ...OPENED, root: "/picked", vault_id: "B" });
    const w = await load();
    await press(w, "vault-left-retry");
    await press(w, "no-vault-open");
    tried(OPENED);
    await flushPromises();
    expect(w.get("header").text()).toContain("/picked");
    expect(w.get("header").text()).not.toContain(LEFT);
  });

  it.each([
    ["Try again", "vault-left-retry"],
    ["Open vault…", "no-vault-open"],
  ])("moves focus to the file tree when the vault opens from %s", async (_, button) => {
    lastImpl = () => Promise.resolve(OPENED);
    chooseImpl = () => Promise.resolve(OPENED);
    const w = await load();
    (at(w, button).element as HTMLElement).focus();
    await press(w, button);
    await vi.waitFor(() => expect(onTree(w)).toBe(true));
  });

  it("moves focus to the file tree from <body> too, and leaves it in the theme control", async () => {
    for (const elsewhere of [false, true]) {
      window.sessionStorage.clear();
      chooseImpl = () => Promise.resolve(OPENED);
      const w = await load();
      const theme = at(w, "theme-switch").element as HTMLElement;
      if (elsewhere) theme.focus();
      else (document.activeElement as HTMLElement).blur();
      await press(w, "no-vault-open");
      await vi.waitFor(() => expect(elsewhere ? document.activeElement === theme : onTree(w)).toBe(true));
      unload();
    }
  });
});
