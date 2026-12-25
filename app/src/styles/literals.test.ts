// Task #250 (theming study task 3; NFR-USE-03, NFR-USE-02, US-38; findings 1.3 A and C): the no-literal-colour
// guard. Outside styles/tokens.css, app code paints with roles: no colour literal, no brand constant or ramp
// step, and no var() of a property nobody defines (its fallback literal would be what paints). Justified
// exceptions are listed, with a reason, in colour-allowlist.json.

import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";
import { describe, expect, it } from "vitest";

import allowlist from "./colour-allowlist.json";

const SRC = resolve(__dirname, "..");
const TOKENS_CSS = join(__dirname, "tokens.css");

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sourceFiles(path);
    return /\.(ts|vue|css)$/.test(name) && !/\.test\.ts$/.test(name) ? [path] : [];
  });
}

const SOURCES = [...sourceFiles(SRC), resolve(SRC, "../index.html")].map((path) => ({
  file: relative(SRC, path).split(sep).join("/"),
  path,
  code: stripComments(readFileSync(path, "utf8")),
}));

function stripComments(source: string): string {
  return source.replace(/\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->/g, "").replace(/(^|\s)\/\/.*$/gm, "$1");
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

/** Every colour literal and raw brand or ramp variable in comment-free code. Named colours count only in a paint
 * declaration, style assignment or SVG attribute, so prose, identifiers and `white-space` do not. */
function findings(code: string): string[] {
  // `%23` is `#` inside an SVG data URI. An `href` or `url()` fragment and an id selector are not colours.
  const hexOrFn =
    /(?:(?<=[:\s(,"'`=])(?<!(?:href=|url\()["'`]?)#|%23)(?:[0-9a-f]{8}|[0-9a-f]{6}|[0-9a-f]{3,4})(?![\w-]|\s*\{)|\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(/gi;
  const found = [...code.matchAll(hexOrFn)].map((m) => m[0]);
  const prop = "[\\w-]*(?:color|background|border|outline|shadow|fill|stroke|decoration)[\\w-]*";
  const named = new RegExp(`(?<![\\w-])(?:${NAMED.join("|")})(?![\\w-])`, "gi");
  const names = (value: string) => found.push(...[...value.replace(/--[\w-]+/g, "").matchAll(named)].map((n) => n[0]));
  const strings = (value: string) => (value.match(/"[^"]*"|'[^']*'|`[^`]*`/g) ?? []).forEach(names);
  // A declaration's value, across lines, up to `;`, a brace, or the next key of a style object.
  const declared = new RegExp(`(?<![\\w-])${prop}\\s*:((?:(?!,\\s*["']?[\\w-]+["']?\\s*:)[^;{}>])*)`, "gi");
  for (const m of code.matchAll(declared)) names(m[1]);
  // An assignment or attribute, and the two DOM setters: only what is quoted.
  const assigned = new RegExp(`(?<![\\w-])${prop}\\s*=(?!=)([^;\\n]*)`, "gi");
  const setter = new RegExp(`set(?:Attribute|Property)\\(\\s*["'\`]${prop}["'\`]\\s*,([^;\\n]*)`, "gi");
  for (const m of [...code.matchAll(assigned), ...code.matchAll(setter)]) strings(m[1]);
  const raw = /(?<![\w-])--(?:serat-)?(?:brand|ink|paper|indigo|brass|rust|neutral)(?:-[\w-]+)?(?![\w-])/g;
  found.push(...[...code.matchAll(raw)].map((m) => m[0]));
  return found;
}

/** Custom properties read through var() that no source file declares or sets. */
function undefinedReads(sources: string[]): string[] {
  const all = sources.join("\n");
  const defined = new Set(
    [...all.matchAll(/(--[\w-]+)["']?\s*:|setProperty\(\s*["'`](--[\w-]+)/g)].map((m) => m[1] ?? m[2]),
  );
  // A trailing `-` is a template (`var(--serat-type-${step}-size)`), checked where the name is whole.
  const read = [...all.matchAll(/var\(\s*(--[\w-]+)/g)].map((m) => m[1]).filter((name) => !name.endsWith("-"));
  return [...new Set(read)].filter((name) => !defined.has(name)).sort();
}

describe("no-literal-colour guard", () => {
  it("no colour literal or brand/ramp variable outside styles/tokens.css and the allowlist", () => {
    expect(SOURCES.length).toBeGreaterThan(20);
    const found = SOURCES.filter((s) => s.path !== TOKENS_CSS).flatMap((s) =>
      findings(s.code).map((hit) => `${s.file}: ${hit}`),
    );
    const allowed = (allowlist.colour as Array<{ file: string; matches: string[] }>).flatMap((e) => e.matches.map((hit) => `${e.file}: ${hit}`));
    // Occurrence for occurrence: a second copy of an allowed literal fails, and so does a stale entry.
    expect(found.sort()).toEqual(allowed.sort());
  });

  it("every var() read is defined, or listed as set at runtime", () => {
    const listed = (allowlist.runtimeProperties as Array<{ name: string }>).map((e) => e.name);
    expect(undefinedReads(SOURCES.map((s) => s.code))).toEqual(listed.sort());
  });

  it("every allowlist entry gives a reason", () => {
    for (const entry of [...allowlist.colour, ...allowlist.runtimeProperties] as Array<{ reason: string }>) {
      expect(entry.reason.length).toBeGreaterThan(10);
    }
  });

  it("sees every spelling and passes roles", () => {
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
      'el.style.color = "red";',
      '<path fill="white" />',
      `a { background: url("data:image/svg+xml,%3Crect fill='%23ccc'/%3E") }`,
      "a { color: var(--ink) }",
      "a { color: var(--serat-indigo-600) }",
      "a { color: var(--serat-brand-paper) }",
      "const c = `#fff`;",
      "a { text-decoration: underline red }",
      "a { box-shadow: 0 0 1px\n    black; }",
      'el.setAttribute("fill", "red");',
      'el.style.setProperty("color", "red");',
      'ctx.fillStyle = d > 0 ? "red" : other;',
    ];
    for (const code of bad) expect(findings(code), code).toHaveLength(1);
    const good = [
      "a { white-space: nowrap; color: var(--serat-text-primary); background: transparent; }",
      "a { color: color-mix(in srgb, var(--serat-text-link) 60%, transparent); border-color: currentColor }",
      "a { border-color: var(--serat-border-input); color: var(--serat-text-on-indigo) }",
      "// task #151: a red build",
      '<a href="#add">x</a>',
      'a { filter: url("#abc") }',
      "a #abc { margin: 0 }",
      'const s = { color: c,\n  label: "red" };',
    ];
    for (const code of good) expect(findings(stripComments(code)), code).toEqual([]);
  });

  it("sees a var() of an undefined property, fallback or not", () => {
    expect(undefinedReads(["a { color: var(--rust, currentColor) }"])).toEqual(["--rust"]);
    expect(undefinedReads([":root { --x: 1 } a { width: var(--x) }", 'el.style.setProperty("--y", v); var(--y)'])).toEqual([]);
  });
});
