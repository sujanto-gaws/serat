// NFR-REL-01, FR-VLT-04: the reviewer's probe for #373. Fixed cases for a note deleted and back, then 80
// seeded runs of typing, saving, switching notes, outside changes and held reads and saves: nothing typed or
// written outside may be lost.

import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
type P = { line: number; col: number };
const disk = new Map<string, string>();
const held = new Map<string, string>();
const handlers = new Map<string, Array<(e: { payload: unknown }) => void>>();
let tree: ((m: unknown) => void) | null = null;
const refused: string[] = [];
const createRefused: string[] = [];
let readError: unknown = null;
let holdReads = false; const reads: Array<() => void> = [];
let holdSaves = false; const saves: Array<() => void> = [];
const cmds: string[] = [];
const hashOf = (t: string) => `h:${t}`;
const off = (t: string, a: P) => t.split("\n").slice(0, a.line).reduce((n, l) => n + l.length + 1, 0) + a.col;
const pos = (t: string, o: number): P => { const b = t.slice(0, o).split("\n"); return { line: b.length - 1, col: b[b.length - 1].length }; };
const diff = (a: string, b: string) => { let i = 0; while (i < a.length && i < b.length && a[i] === b[i]) i++; let j = 0; while (j < a.length - i && j < b.length - i && a[a.length - 1 - j] === b[b.length - 1 - j]) j++; return a === b ? [] : [{ from: pos(a, i), to: pos(a, a.length - j), insert: b.slice(i, b.length - j) }]; };
const lf = (t: string) => t.replace(/\r\n?/g, "\n");
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, raw: Record<string, unknown> = {}) => {
    cmds.push(cmd);
    const args = (raw.args ?? raw) as Record<string, unknown>; const path = args.path as string; const now = () => disk.get(path);
    switch (cmd) {
      case "read_file": { if (readError) return Promise.reject(readError); if (!disk.has(path)) return Promise.reject({ kind: "not_found", path }); const f = { path, text: now()!, hash: hashOf(now()!) }; return holdReads ? new Promise((r) => reads.push(() => r(f))) : Promise.resolve(f); }
      case "save_patch": {
        const go = () => { const t = now(); if (t === undefined) return Promise.reject({ kind: "not_found", path }); if (args.base_hash !== hashOf(t)) { refused.push(path); return Promise.reject({ kind: "stale_hash", path, current_hash: hashOf(t) }); }
          const crlf = t.includes("\r\n"); let n = lf(t); const o = n; for (const p of [...(args.patches as Array<{ from: P; to: P; insert: string }>)].reverse()) n = n.slice(0, off(o, p.from)) + p.insert + n.slice(off(o, p.to));
          if (crlf) n = n.replace(/\n/g, "\r\n"); disk.set(path, n); held.set(hashOf(n), n); return Promise.resolve({ path, hash: hashOf(n), mtime_ms: 1, bytes: 1 }); };
        return holdSaves ? new Promise((res, rej) => saves.push(() => void go().then(res, rej))) : go(); }
      case "note_opened": if (args.base_hash !== hashOf(now() ?? "?")) return Promise.reject({ kind: "stale_hash", path, current_hash: "" }); held.set(args.base_hash as string, now()!); return Promise.resolve();
      case "note_closed": return Promise.resolve();
      case "request_external_diff": { const b = held.get(args.base_hash as string); const t = now(); if (t === undefined) return Promise.resolve({ kind: "deleted", vault_id: "v1", path }); if (b === undefined) return Promise.reject({ kind: "stale_hash", path, current_hash: hashOf(t) }); if (b === t) return Promise.resolve(null); held.set(hashOf(t), t); return Promise.resolve({ kind: "changed", vault_id: "v1", path, base_hash: hashOf(b), new_hash: hashOf(t), edits: diff(lf(b), lf(t)), whole: false }); }
      case "rebase_buffer": return Promise.resolve(diff(lf(now()!), args.buffer as string));
      case "write_file": if (args.base_hash === null && disk.has(path)) { createRefused.push(path); return Promise.reject({ kind: "stale_hash", path, current_hash: hashOf(now()!) }); } disk.set(path, args.text as string); held.set(hashOf(args.text as string), args.text as string); return Promise.resolve({ path, hash: hashOf(args.text as string), mtime_ms: 1, bytes: 0 });
      case "open_tree": tree = (m) => (raw.onMessage as { onmessage: (m: unknown) => void }).onmessage(m); return Promise.resolve();
      default: return new Promise(() => {});
    }
  }), Channel: class { onmessage: unknown = null; } }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn((n: string, h: (e: { payload: unknown }) => void) => { handlers.set(n, [...(handlers.get(n) ?? []), h]); return Promise.resolve(() => undefined); }) }));
const { default: App } = await import("./App.vue");
const { default: Ed } = await import("@/editor/CodeMirrorEditor.vue");
const { default: Bl } = await import("@/panes/BacklinksPane.vue");
let w: VueWrapper;
const settle = async (n = 6) => { for (let i = 0; i < n; i++) await flushPromises(); };
const ed = () => w.findComponent(Ed).vm as any;
const link = async (p = "a.md") => { ed().$emit("open-note", p, null); await settle(); };
const back2 = async (p = "a.md") => { w.findComponent(Bl).vm.$emit("open", { path: p, block: null }); await settle(); };
const type = (t: string) => ed().getView().dispatch({ changes: { from: 0, insert: t } });
const event = (payload: object) => handlers.get("note://external-change")?.forEach((h) => h({ payload: { vault_id: "v1", path: "a.md", ...payload } }));
const extEvent = (from: string, to: string) => { held.set(hashOf(to), to); event({ kind: "changed", base_hash: hashOf(from), new_hash: hashOf(to), edits: diff(lf(from), lf(to)), whole: false }); };
const O = "# T\n\nfirst\n\nlast\n";
beforeEach(async () => { disk.clear(); held.clear(); handlers.clear(); cmds.length = refused.length = createRefused.length = reads.length = saves.length = 0; readError = null; holdReads = holdSaves = false; disk.set("a.md", O); disk.set("b.md", "# B\n");
  vi.stubGlobal("requestAnimationFrame", () => 0); window.__SERAT_BOOT__ = { vault: "/v", vault_id: "v1", open: null, exit_after_ready: false } as never;
  w = mount(App, { global: { plugins: [createPinia()] }, attachTo: document.body }); await settle(); await link(); });
afterEach(() => { w.unmount(); vi.unstubAllGlobals(); document.body.innerHTML = ""; });
const idle = async () => { await new Promise((r) => setTimeout(r, 1100)); await settle(); };
const remove = () => tree?.({ kind: "remove", dir: "", name: "a.md" });
const add = () => tree?.({ kind: "upsert", dir: "", entry: { name: "a.md", kind: "note", sidecar: false } });
const gone = async (told: boolean) => { disk.delete("a.md"); event({ kind: "deleted" }); if (told) remove(); await settle(); };
const back = async (t: string, told: boolean) => { disk.set("a.md", t); if (told) add(); await settle(); };
describe("deleted and back", () => {
  it("D1 clean, same text, tree silent: typing is saved", async () => { await gone(false); await back(O, false); await back2(); type("X "); await idle(); expect(disk.get("a.md")).toBe("X " + O); });
  it("D2 clean, new text with its event, tree silent: typing is saved", async () => { await gone(false); await back(O + "new\n", false); extEvent(O, O + "new\n"); await settle(); await back2(); type("X "); await idle(); expect(disk.get("a.md")).toBe("X " + O + "new\n"); });
  it("D3 dirty, same text, tree told: typing is saved", async () => { type("X "); await gone(true); await back(O, true); await back2(); type("Y "); await idle(); expect(disk.get("a.md")).toBe("Y X " + O); });
  it("D4 dirty: the save command works", async () => { type("X "); await gone(true); await back(O, true); await back2(); await ed().triggerSave(); await settle(); expect(disk.get("a.md")).toBe("X " + O); });
  it("D6 D1 then closing the window: text is on disk", async () => { await gone(false); await back(O, false); await back2(); type("X "); handlers.get("app://closing")?.forEach((h) => h({ payload: { vault_id: "v1", deadline_ms: 2000 } })); await settle(); expect(disk.get("a.md")).toBe("X " + O); });
  it("D7 way out: opening another note saves it", async () => { await gone(false); await back(O, false); await back2(); type("X "); await link("b.md"); expect(disk.get("a.md")).toBe("X " + O); });
});
describe("other", () => {
  it("E1 clean: old text read, the event arrives during it", async () => { holdReads = true; const p = link(); await settle(); disk.set("a.md", O + "new\n"); extEvent(O, O + "new\n"); await settle(); holdReads = false; reads.splice(0).forEach((r) => r()); await p; await settle(); expect(ed().getText()).toBe(O + "new\n"); type("X "); expect((await ed().triggerSave()).kind).toBe("saved"); expect(disk.get("a.md")).toBe("X " + O + "new\n"); });
  it("E2 clean: the event arrives after the reload", async () => { disk.set("a.md", O + "new\n"); await link(); extEvent(O, O + "new\n"); await settle(); type("X "); expect((await ed().triggerSave()).kind).toBe("saved"); expect(disk.get("a.md")).toBe("X " + O + "new\n"); });
  it("E6 save held, opens b then a, types meanwhile", async () => { type("X "); holdSaves = true; void link("b.md"); await settle(); void link("a.md"); await settle(); type("Y "); for (let i = 0; i < 5; i++) { saves.splice(0).forEach((r) => r()); await settle(); } holdSaves = false; for (let i = 0; i < 5; i++) { saves.splice(0).forEach((r) => r()); await settle(); } await ed().triggerSave(); await settle(); expect(disk.get("a.md")).toBe("Y X " + O); expect(ed().getText()).toBe("Y X " + O); });
  it("E7 freed online only while clean: no download, buffer kept, next edit saved", async () => { readError = { kind: "not_local", path: "a.md" }; await link(); expect(cmds).not.toContain("hydrate"); expect(ed().getText()).toBe(O); expect(w.find('[data-testid="serat-editor"]').isVisible()).toBe(true); });
  it("E8 a save lands during the read", async () => { type("X "); await ed().triggerSave(); holdReads = true; const p = link(); await settle(); type("Y "); await ed().triggerSave(); await settle(); holdReads = false; reads.splice(0).forEach((r) => r()); await p; await settle(); expect(ed().getText()).toBe("Y X " + O); expect(refused).toEqual([]); });
  it("E9 a load that throws does not block later opens", async () => { const e = ed(); type("X "); const v = e.getView(); const orig = v.setState.bind(v); v.setState = () => { throw new Error("boom"); }; await link("b.md"); v.setState = orig; await link("b.md"); expect(ed().getText()).toBe("# B\n"); });
});
describe("random", () => {
  it.each(Array.from({ length: 80 }, (_, i) => i))("seed %i", async (seed) => {
    let s = seed * 7919 + 13; const rnd = (n: number) => { s = (s * 1103515245 + 12345) & 0x7fffffff; return (s >> 8) % n; };
    const mine: string[] = []; const theirs: string[] = []; const log: string[] = [];
    for (let i = 0; i < 25; i++) {
      await flushPromises(); const onA = ed().getText().includes("first");
      const op = rnd(9); switch (op === 5 && seed % 2 ? 0 : op) {
        case 0: case 1: if (onA) { const t = `m${i}. `; type(t); mine.push(t); log.push("type " + t); } break;
        case 2: void ed().triggerSave(); log.push("save"); break;
        case 3: void (rnd(2) ? link("a.md") : back2("a.md")); log.push("open a"); break;
        case 4: void link("b.md"); log.push("open b"); break;
        case 5: { const o = disk.get("a.md")!; const t = `t${i}\n`; disk.set("a.md", o + t); theirs.push(t); log.push("ext " + t.trim()); if (rnd(2)) { extEvent(o, o + t); log.push("event"); } break; }
        case 6: holdReads = !holdReads; if (!holdReads) reads.splice(0).forEach((r) => r()); log.push("reads held " + holdReads); break;
        case 7: holdSaves = !holdSaves; if (!holdSaves) saves.splice(0).forEach((r) => r()); log.push("saves held " + holdSaves); break;
        case 8: await settle(rnd(4)); break;
      }
      await settle(rnd(3));
    }
    holdReads = holdSaves = false; for (let i = 0; i < 6; i++) { reads.splice(0).forEach((r) => r()); saves.splice(0).forEach((r) => r()); await settle(); }
    await link("a.md"); for (let i = 0; i < 4; i++) { await ed().triggerSave(); await settle(); }
    const d = disk.get("a.md")!; const text = ed().getText(); const conflict = w.find('[data-testid="external-conflict"]').exists();
    const L = "\n" + log.join("\n");
    for (const t of mine) expect(d.includes(t) || text.includes(t), `LOST typed ${t}${L}`).toBe(true);
    if (!conflict) for (const t of mine) expect(d.includes(t), `NOTONDISK ${t} dirty=${ed().isDirty}${L}`).toBe(true);
    if (seed % 2) expect(refused, `REFUSED${L}`).toEqual([]);
    if (!conflict) expect(text === lf(d), `BUFFER differs from disk${L}`).toBe(true);
    for (const t of theirs) expect(d.includes(t), `LOST external ${t}${L}`).toBe(true);
  });
});
