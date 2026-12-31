// Task #104 (NFR-USE-01, FR-EDT-01; editor.md Live-preview typography, acceptance 1): every `--serat-*`
// custom property the app reads is defined in styles/tokens.css, and tokens.css agrees with
// docs/03-design/ui/tokens.json: every colour ramp and role, and every type-scale step, resolves to the same value.

import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { declarations, resolve as resolveIn, themes, type Declarations } from "../test/themeBlocks";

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

const THEMES = themes(CSS);
// Every property the app may read is declared by the light (unconditional) blocks.
const defs = THEMES.light;
const resolved = (name: string) => resolveIn(defs, name);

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
});

// tokens.json per theme: color.* is light's base, theme.<name> adds or corrects on top of it.
const colourGroups = Object.entries(TOKENS.color as Record<string, Record<string, string>>).filter(([g]) => g !== "role");
const BASE_RAMPS = colourGroups.flatMap(([group, entries]) =>
  Object.entries(entries)
    .filter(([key]) => !key.startsWith("_"))
    .map(([key, value]): [string, string] => [group === "brand" ? `--serat-brand-${key}` : `--serat-${group}-${key}`, value]),
);
const roles = (map: Record<string, string>) =>
  Object.entries(map)
    .filter(([role]) => !role.startsWith("_"))
    .map(([role, value]): [string, string] => [roleProperty(role), value]);
const ramps = (map: Record<string, string>) =>
  Object.entries(map).map(([key, value]): [string, string] => [`--serat-${key}`, value]);
const { light: LIGHT, dark: DARK } = TOKENS.theme;
const expectedLight = new Map([
  ...BASE_RAMPS,
  ...ramps(LIGHT.ramp),
  ...roles(TOKENS.color.role),
  ...roles(LIGHT.role),
  ["--serat-lp-link-underline-alpha", LIGHT["link-underline-alpha"]],
]);
const expectedDark = new Map([
  ...expectedLight,
  ...ramps(DARK.ramp),
  ...roles(DARK.role),
  ["--serat-elevation-overlay", DARK["elevation-overlay"]],
]);

describe("tokens.css agrees with tokens.json", () => {
  const cases: Array<[string, Declarations, Map<string, string>]> = [
    ["light", THEMES.light, expectedLight],
    ["dark", THEMES.dark, expectedDark],
    ["system dark", THEMES.systemDark, expectedDark],
  ];
  it.each(cases)("every colour ramp and role, %s", (_name, actual, expected) => {
    expect(expected.size).toBeGreaterThan(60);
    for (const [prop, value] of expected) {
      expect(norm(resolveIn(actual, prop)), prop).toBe(norm(literal(value)));
    }
  });

  it("the two dark blocks are equal", () => {
    expect(THEMES.explicit.size).toBeGreaterThan(38);
    expect([...THEMES.system]).toEqual([...THEMES.explicit]);
  });

  it("each theme sets color-scheme, and accent-color follows the interactive role", () => {
    expect(THEMES.light.get("color-scheme")).toBe("light");
    expect(THEMES.dark.get("color-scheme")).toBe("dark");
    expect(THEMES.systemDark.get("color-scheme")).toBe("dark");
    for (const theme of [THEMES.light, THEMES.dark, THEMES.systemDark]) {
      expect(theme.get("accent-color")).toBe("var(--serat-accent-interactive)");
    }
  });

  it("the PDF sheet and its skeleton are the page ground, white in both themes", () => {
    const viewer = readFileSync(join(SRC, "viewers/PdfViewer.vue"), "utf8");
    for (const name of ["sheet", "skeleton"]) {
      const body = new RegExp(`^\\.${name} \\{([^}]*)\\}`, "m").exec(viewer)![1];
      expect(body, name).toContain("background: var(--serat-surface-page);");
    }
  });

  it("the image checkerboard reads its own role, which differs between the themes", () => {
    const viewer = readFileSync(join(SRC, "viewers/ImageViewer.vue"), "utf8");
    expect(/^\.stage \{([^}]*)\}/m.exec(viewer)![1]).toContain("repeating-conic-gradient(var(--serat-surface-checker) ");
  });

  it("viewer buttons take their text colour from a role, not the engine's default", () => {
    for (const [file, selector] of [
      ["viewers/PdfViewer.vue", "\\.toolbar button"],
      ["viewers/ImageViewer.vue", "\\.toolbar button"],
      ["viewers/ViewerHost.vue", "button"],
    ]) {
      const body = new RegExp(`^${selector} \\{([^}]*)\\}`, "m").exec(readFileSync(join(SRC, file), "utf8"))![1];
      expect(body, file).toContain("color: var(--serat-text-primary);");
    }
  });

  it("the shell and page ground read roles", () => {
    const style = readFileSync(join(SRC, "style.css"), "utf8");
    const rule = (selector: string) => declarations(new RegExp(`^${selector} \\{([^}]*)\\}`, "m").exec(style)![1]);
    expect(rule("body").get("background")).toBe("var(--serat-surface-app)");
    expect(rule("body").get("color")).toBe("var(--serat-text-primary)");
    expect(rule("\\.titlebar").get("background")).toBe("var(--serat-titlebar-bg)");
    expect(rule("\\.titlebar").get("color")).toBe("var(--serat-titlebar-text)");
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
  it("styles/tokens.css ends with tokens-themes.css, verbatim", () => {
    expect(CSS.endsWith(readFileSync(join(ui, "tokens-themes.css"), "utf8"))).toBe(true);
  });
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
