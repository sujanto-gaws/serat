// WCAG 2.x contrast, computed from the token values in tokens.css rather than asserted by eye: every pair in
// docs/03-design/ui/theme-matrix.md, in every theme block tokens.css declares (#249, #250; NFR-USE-02,
// NFR-USE-03, US-38, editor.md acceptance 10).

import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { everyTheme, resolve as resolveIn } from "../test/themeBlocks";

const CSS = readFileSync(join(__dirname, "tokens.css"), "utf8");
const THEMES = everyTheme(CSS);
/** The matrix column that prints each shipped block's ratios. A block with no column is held to the floor only. */
const DARK_BLOCKS = [':root[data-theme="dark"]', '@media (prefers-color-scheme: dark) :root:not([data-theme="light"])'];
const COLUMN: Record<string, "light" | "dark"> = { light: "light", [DARK_BLOCKS[0]]: "dark", [DARK_BLOCKS[1]]: "dark" };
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

  describe.each([...THEMES.keys()])("%s", (theme) => {
    const defs = THEMES.get(theme)!;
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
      const column = COLUMN[theme];
      if (!column) return;
      // The printed ratio, to its two decimals; an alpha composite also rounds to 8-bit channels.
      const tolerance = row.fg === "link underline" || / at \d+%$/.test(row.fg) ? 0.06 : 0.006;
      expect(Math.abs(measured - row[column])).toBeLessThan(tolerance);
    });
  });
});

describe("theme block discovery", () => {
  it("finds the shipped blocks", () => {
    expect([...THEMES.keys()]).toEqual(expect.arrayContaining(Object.keys(COLUMN)));
  });

  it("picks up a further block, and skips one that only changes motion", () => {
    const extra = `${CSS}
      :root[data-theme="sepia"] { --serat-surface: #F4ECD8; }
      @media (prefers-contrast: more) { :root { --serat-border-hairline: #000000; } }
      @media print { :root { --serat-duration-micro: 1ms; } }`;
    const added = [...everyTheme(extra).keys()].filter((k) => !THEMES.has(k));
    expect(added).toEqual([':root[data-theme="sepia"]', "@media (prefers-contrast: more) :root"]);
    expect(everyTheme(extra).get(added[0])!.get("--serat-surface")).toBe("#F4ECD8");
  });
});

describe("theme block resolver", () => {
  const probe = everyTheme(`
    :root { --serat-a: #111111; --serat-b: #222222; }
    :root[data-theme="dark"] { --serat-a: #AAAAAA; --serat-b: #BBBBBB; }
    @media (prefers-contrast: more) {
      :root { --serat-a: #000000; }
      :root[data-theme="dark"] { --serat-a: #FFFFFF; }
    }
  `);

  it("keeps the @media of every rule inside it", () => {
    expect([...probe.keys()]).toEqual([
      "light",
      ':root[data-theme="dark"]',
      "@media (prefers-contrast: more) :root",
      '@media (prefers-contrast: more) :root[data-theme="dark"]',
    ]);
    expect(probe.get(':root[data-theme="dark"]')!.get("--serat-a")).toBe("#AAAAAA");
  });

  it("lays a conditional dark block over dark", () => {
    const more = probe.get('@media (prefers-contrast: more) :root[data-theme="dark"]')!;
    expect([more.get("--serat-a"), more.get("--serat-b")]).toEqual(["#FFFFFF", "#BBBBBB"]);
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
