// WCAG 2.x contrast, computed from the token values in tokens.css rather than asserted by eye: every pair in
// docs/03-design/ui/theme-matrix.md, in both themes (#249; NFR-USE-02, NFR-USE-03, editor.md acceptance 10).

import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { resolve as resolveIn, themes } from "../test/themeBlocks";

const THEMES = themes(readFileSync(join(__dirname, "tokens.css"), "utf8"));
const MATRIX = readFileSync(resolve(__dirname, "../../../docs/03-design/ui/theme-matrix.md"), "utf8");

const rgb = (h: string) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
const lum = (h: string) => {
  const [r, g, b] = rgb(h).map((c) => {
    const x = c / 255;
    return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const ratio = (a: string, b: string) => {
  const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};
const over = (fg: string, bg: string, alpha: number) =>
  "#" + rgb(fg).map((c, i) => Math.round(c * alpha + rgb(bg)[i] * (1 - alpha)).toString(16).padStart(2, "0")).join("");

/** Rows of one matrix table: foreground, ground, and the printed ratios. */
function pairs(heading: string) {
  const section = MATRIX.split(/^## /m).find((s) => s.startsWith(heading))!;
  return [...section.matchAll(/^\| ([a-z][^|]*?) \| ([a-z-]+) \| ([\d.]+) \| ([\d.]+) \|/gm)].map((m) => ({
    fg: m[1],
    bg: m[2],
    light: Number(m[3]),
    dark: Number(m[4]),
  }));
}

describe.each([
  ["Text", 4.5, 61],
  ["Components", 3, 42],
] as const)("theme matrix, %s pairs (>= %s:1)", (heading, floor, count) => {
  const rows = pairs(heading);
  it(`has ${count} pairs`, () => expect(rows).toHaveLength(count));

  describe.each(["light", "dark", "systemDark"] as const)("%s", (theme) => {
    const defs = THEMES[theme];
    const hex = (name: string) => resolveIn(defs, name);
    const ground = (bg: string) => hex(defs.has(`--serat-surface-${bg}`) ? `--serat-surface-${bg}` : `--serat-${bg}`);
    const ink = (fg: string, bg: string) => {
      if (fg === "link underline") {
        return over(hex("--serat-text-link"), bg, parseInt(hex("--serat-lp-link-underline-alpha"), 10) / 100);
      }
      const faded = /^(.+) at (\d+)%$/.exec(fg);
      return faded ? over(hex(`--serat-${faded[1]}`), bg, Number(faded[2]) / 100) : hex(`--serat-${fg}`);
    };
    it.each(rows)("$fg on $bg", (row) => {
      const bg = ground(row.bg);
      const measured = ratio(ink(row.fg, bg), bg);
      expect(measured).toBeGreaterThanOrEqual(floor);
      // The printed ratio, to its two decimals; an alpha composite also rounds to 8-bit channels.
      const tolerance = row.fg === "link underline" || / at \d+%$/.test(row.fg) ? 0.06 : 0.006;
      expect(Math.abs(measured - (theme === "light" ? row.light : row.dark))).toBeLessThan(tolerance);
    });
  });
});

describe("text-tertiary", () => {
  it("text-tertiary carries no essential text in the editor stylesheets", () => {
    const dir = resolve(__dirname, "../editor");
    for (const file of ["livePreview.css", "livePreviewSupplement.css"]) {
      expect(readFileSync(join(dir, file), "utf8"), file).not.toMatch(/color:\s*var\(--serat-text-tertiary\)/);
    }
  });
});
