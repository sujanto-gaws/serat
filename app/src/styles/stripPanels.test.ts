// FR-VLT-12, NFR-USE-01: the status strip keeps its facts on one line (style.css), and a panel opened from one of
// those facts is a descendant of it, so it inherits `nowrap` and its sentences and paths run past its edge unless
// the panel resets it. jsdom computes no layout, so this checks the declaration, not the rendering.

import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = resolve(__dirname, "..");

const vueFiles = (dir: string): string[] =>
  readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return vueFiles(path);
    return name.endsWith(".vue") ? [path] : [];
  });

describe("status-strip panels", () => {
  it("every panel inside a nowrap strip fact lets its text wrap", () => {
    const style = readFileSync(join(SRC, "style.css"), "utf8");
    const nowrap = /((?:^\.statusbar \.[\w-]+,?\n?)+)\s*\{[^}]*white-space: nowrap;/m.exec(style)![1];
    const facts = [...nowrap.matchAll(/\.statusbar \.([\w-]+)/g)].map((m) => m[1]);

    const checked: string[] = [];
    for (const file of vueFiles(SRC)) {
      const source = readFileSync(file, "utf8");
      if (!facts.some((fact) => source.includes(`class="${fact}"`))) continue;
      for (const [, panel] of source.matchAll(/class="([\w-]+-panel)"/g)) {
        const body = new RegExp(`^\\.${panel} \\{([^}]*)\\}`, "m").exec(source)?.[1];
        expect(body, panel).toContain("white-space: normal;");
        checked.push(panel);
      }
    }
    // Named, so that a change in the markup cannot leave this passing with nothing checked.
    expect(checked.sort()).toEqual(["not-local-panel", "refused-panel", "settings-panel"]);
  });
});
