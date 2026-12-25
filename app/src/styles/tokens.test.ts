// Task #104 (NFR-USE-01, FR-EDT-01; editor.md Live-preview typography, acceptance 1): every `--serat-*`
// custom property the app reads is defined in styles/tokens.css, and tokens.css agrees with
// docs/03-design/ui/tokens.json: every colour ramp and role, and every type-scale step, resolves to the same value.

import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = resolve(__dirname, "..");
const CSS = readFileSync(join(__dirname, "tokens.css"), "utf8");
const JSON_TEXT = readFileSync(resolve(SRC, "../../docs/03-design/ui/tokens.json"), "utf8");
const TOKENS = JSON.parse(JSON_TEXT);

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === "generated" || name === "build" ? [] : sourceFiles(path);
    return /\.(ts|vue|css)$/.test(name) && !/\.test\.ts$/.test(name) ? [path] : [];
  });
}

/** Set per line by a class (`serat-depth-N`, livePreviewSupplement.css), read with a fallback: not a token. */
const PER_LINE = "--serat-depth";

const defs = new Map<string, string>(
  [...CSS.matchAll(/^\s*(--serat-[a-z0-9-]+)\s*:\s*([^;]+);/gm)].map((m) => [m[1], m[2].trim()]),
);

/** A custom property's value with `var()` references followed to the end. */
function resolved(name: string, depth = 0): string {
  const raw = defs.get(name);
  if (raw === undefined || depth > 8) throw new Error(`undefined ${name}`);
  const ref = /^var\((--serat-[a-z0-9-]+)\)$/.exec(raw);
  return ref ? resolved(ref[1], depth + 1) : raw;
}

/** tokens.json `{a.b.c}` references followed to a literal. */
function literal(value: string): string {
  const ref = /^\{(.+)\}$/.exec(value);
  if (!ref) return value;
  const path = ref[1].split(".");
  const walk = (root: any) => path.reduce((o: any, k) => o?.[k], root);
  return literal((walk(TOKENS.color) ?? walk(TOKENS)) as string); // colour refs are relative to `color`
}

const norm = (v: string) => v.trim().toLowerCase();

/** tokens.json role `bg-X` is `--serat-surface-X` (`bg-surface` is `--serat-surface`, `bg-surface-X` is `surface-X`). */
function roleProperty(role: string): string {
  if (role === "bg-surface") return "--serat-surface";
  if (role.startsWith("bg-surface-")) return `--serat-${role.slice(3)}`;
  if (role.startsWith("bg-")) return `--serat-surface-${role.slice(3)}`;
  return `--serat-${role}`;
}

/** CSS named colours (CSS Color 4). `transparent` and `currentColor` carry no theme and are not listed. */
const NAMED = (
  "aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet brown burlywood " +
  "cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray " +
  "darkgreen darkgrey darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen " +
  "darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue dimgray dimgrey dodgerblue " +
  "firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite gold goldenrod gray green greenyellow grey honeydew " +
  "hotpink indianred indigo ivory khaki lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan " +
  "lightgoldenrodyellow lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray " +
  "lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine mediumblue " +
  "mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen mediumturquoise mediumvioletred " +
  "midnightblue mintcream mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid " +
  "palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum powderblue purple " +
  "rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue " +
  "slateblue slategray slategrey snow springgreen steelblue tan teal thistle tomato turquoise violet wheat white " +
  "whitesmoke yellow yellowgreen"
).split(" ");

/** Every colour literal in a source file, comments stripped. Named colours count only in a paint declaration's
 * value (CSS or a style object), so prose, identifiers and `white-space` do not. */
function colourLiterals(source: string): string[] {
  const code = source.replace(/\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->/g, "").replace(/(^|\s)\/\/.*$/gm, "");
  const hexOrFn = /(?<=[:\s(,"'])#(?:[0-9a-f]{8}|[0-9a-f]{6}|[0-9a-f]{3,4})(?![\w-])|\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(/gi;
  const found = [...code.matchAll(hexOrFn)].map((m) => m[0]);
  const paint = /(?<![\w-])[\w-]*(?:color|background|border|outline|shadow|fill|stroke)[\w-]*\s*:\s*([^;{}\n]*)/gi;
  const named = new RegExp(`(?<![\\w-])(?:${NAMED.join("|")})(?![\\w-])`, "gi");
  for (const m of code.matchAll(paint)) {
    found.push(...[...m[1].replace(/--[\w-]+/g, "").matchAll(named)].map((n) => n[0]));
  }
  return found;
}

describe("token coverage", () => {
  it("every var(--serat-*) read under src/ has a definition in styles/tokens.css", () => {
    const missing: string[] = [];
    for (const file of sourceFiles(SRC)) {
      if (file === join(__dirname, "tokens.css")) continue;
      const text = readFileSync(file, "utf8");
      for (const m of text.matchAll(/var\((--serat-[a-z0-9-]+)/g)) {
        if (!defs.has(m[1]) && m[1] !== PER_LINE) missing.push(`${file.slice(SRC.length + 1)}: ${m[1]}`);
      }
    }
    expect(missing).toEqual([]);
  });

  // #230 (theming-study §1.3 A and C): app code reads roles, so a theme is one reassignment of them.
  it("no colour literal under src/ outside styles/tokens.css", () => {
    const found: string[] = [];
    for (const file of sourceFiles(SRC)) {
      if (file === join(__dirname, "tokens.css")) continue;
      for (const hit of colourLiterals(readFileSync(file, "utf8"))) found.push(`${file.slice(SRC.length + 1)}: ${hit}`);
    }
    expect(found).toEqual([]);
  });

  it("the colour-literal guard sees every spelling and passes roles", () => {
    const bad = [
      "a { color: #fff; }",
      "a { border: 1px solid #0003 }",
      "a { color: rgba(0, 0, 0, 0.5) }",
      "a { color: hsl(0 0% 0%) }",
      "a { color: hwb(0 0% 0%) }",
      "a { color: oklch(0.5 0.1 200) }",
      "a { color: color(display-p3 1 0 0) }",
      "a { color: white; }",
      "a { box-shadow: 0 0 2px Black }",
      'const t = { borderLeft: "3px solid rebeccapurple" };',
    ];
    for (const code of bad) expect(colourLiterals(code), code).toHaveLength(1);
    const good = [
      "a { white-space: nowrap; color: var(--serat-text-primary); background: transparent; }",
      "a { color: color-mix(in srgb, var(--serat-text-link) 60%, transparent); border-color: currentColor }",
      "// task #151: a red build",
    ];
    for (const code of good) expect(colourLiterals(code), code).toEqual([]);
  });

  it("the P0 shell variables are aliases of the brand tokens, not copies", () => {
    const style = readFileSync(join(SRC, "style.css"), "utf8");
    for (const name of ["indigo", "brass", "ink", "paper"]) {
      expect(style).toMatch(new RegExp(`--${name}:\\s*var\\(--serat-brand-${name}\\)`));
    }
  });
});

describe("tokens.css agrees with tokens.json", () => {
  it("every colour in color.brand and the ramps", () => {
    let checked = 0;
    for (const [group, entries] of Object.entries(TOKENS.color as Record<string, Record<string, string>>)) {
      if (group === "role") continue;
      for (const [key, value] of Object.entries(entries)) {
        if (key.startsWith("_")) continue;
        const prop = group === "brand" ? `--serat-brand-${key}` : `--serat-${group}-${key}`;
        expect(norm(resolved(prop)), prop).toBe(norm(literal(value)));
        checked++;
      }
    }
    expect(checked).toBeGreaterThan(20);
  });

  it("every colour role", () => {
    let checked = 0;
    for (const [role, value] of Object.entries(TOKENS.color.role as Record<string, string>)) {
      if (role.startsWith("_")) continue;
      expect(norm(resolved(roleProperty(role))), role).toBe(norm(literal(value)));
      checked++;
    }
    expect(checked).toBeGreaterThan(25);
  });

  it("every type-scale step: size, line height, tracking and weight", () => {
    for (const [step, spec] of Object.entries(TOKENS.typography.scale as Record<string, any>)) {
      expect(norm(resolved(`--serat-type-${step}-size`)), step).toBe(norm(spec.size));
      expect(norm(resolved(`--serat-type-${step}-line`)), step).toBe(norm(spec.lineHeight));
      expect(norm(resolved(`--serat-type-${step}-tracking`)), step).toBe(norm(spec.tracking));
      expect(Number(resolved(`--serat-type-${step}-weight`)), step).toBe(spec.weight ?? 400);
    }
  });

  it("the type families, measure and live-preview values", () => {
    for (const [k, v] of Object.entries(TOKENS.typography.families as Record<string, string>)) {
      expect(norm(resolved(`--serat-font-${k}`)).replace(/["']/g, ""), k).toBe(norm(v).replace(/["']/g, ""));
    }
    expect(resolved("--serat-measure-editor")).toBe(TOKENS.typography.measure.editor);
    expect(resolved("--serat-lp-link-underline-alpha")).toBe(TOKENS["live-preview"]["link-underline-alpha"]);
  });
});

describe("the installed copies are the designer's files", () => {
  const ui = resolve(SRC, "../../docs/03-design/ui");
  it("styles/tokens.css is docs/03-design/ui/tokens.css, byte for byte", () => {
    expect(CSS).toBe(readFileSync(join(ui, "tokens.css"), "utf8"));
  });
  it("editor/livePreview.css is live-preview.css up to the split-preview section", () => {
    const ref = readFileSync(join(ui, "live-preview.css"), "utf8");
    const editorPart = ref.slice(0, ref.indexOf("/* ---- Split preview and embeds")).trimEnd() + "\n";
    expect(readFileSync(join(SRC, "editor/livePreview.css"), "utf8")).toBe(editorPart);
  });
  it("styles/prose.css carries the rest of live-preview.css", () => {
    const ref = readFileSync(join(ui, "live-preview.css"), "utf8");
    expect(readFileSync(join(SRC, "styles/prose.css"), "utf8")).toContain(ref.slice(ref.indexOf("/* ---- Split preview and embeds")));
  });
});
