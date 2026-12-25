// The themes as styles/tokens.css declares them (#249; NFR-USE-03): one value per property per theme,
// by the cascade. Not imported by the app.

export type Declarations = Map<string, string>;

/** `selector { decls }` blocks, with the enclosing `@media` query if any. tokens.css nests no deeper. */
function rules(css: string): Array<{ media: string; selector: string; body: string }> {
  const code = css.replace(/\/\*[\s\S]*?\*\//g, "");
  return [...code.matchAll(/(?:(@media[^{]*)\{\s*)?([^{}@]+)\{([^{}]*)\}/g)].map((m) => ({
    media: (m[1] ?? "").trim(),
    selector: m[2].replace(/^[\s}]+/, "").trim(),
    body: m[3],
  }));
}

export function declarations(body: string): Declarations {
  return new Map([...body.matchAll(/([a-z0-9-]+)\s*:\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
}

/** Every theme block present, each laid over the unconditional `:root` blocks, keyed `[@media ]selector`
 * (`light` for the base). A block that sets only motion durations is not a theme. */
export function everyTheme(css: string): Map<string, Declarations> {
  const byKey = new Map<string, Declarations>();
  for (const r of rules(css)) {
    const key = [r.media, r.selector].filter(Boolean).join(" ");
    byKey.set(key, new Map([...(byKey.get(key) ?? []), ...declarations(r.body)]));
  }
  const light = byKey.get(":root") ?? new Map<string, string>();
  const out = new Map([["light", light]]);
  for (const [key, block] of byKey) {
    if (key === ":root" || [...block.keys()].every((p) => p.startsWith("--serat-duration-"))) continue;
    out.set(key, new Map([...light, ...block]));
  }
  return out;
}

export function themes(css: string) {
  const all = rules(css);
  const block = (media: string, selector: string): Declarations =>
    new Map(all.filter((r) => r.media === media && r.selector === selector).flatMap((r) => [...declarations(r.body)]));
  const light = block("", ":root");
  const explicit = block("", ':root[data-theme="dark"]');
  const system = block("@media (prefers-color-scheme: dark)", ':root:not([data-theme="light"])');
  return {
    explicit,
    system,
    light,
    /** `data-theme="dark"`. */
    dark: new Map([...light, ...explicit]),
    /** No `data-theme` attribute while the OS asks for dark. */
    systemDark: new Map([...light, ...system]),
  };
}

/** A custom property's value with `var()` references followed to the end, within one theme. */
export function resolve(defs: Declarations, name: string, depth = 0): string {
  const raw = defs.get(name);
  if (raw === undefined || depth > 8) throw new Error(`undefined ${name}`);
  const ref = /^var\((--serat-[a-z0-9-]+)\)$/.exec(raw);
  return ref ? resolve(defs, ref[1], depth + 1) : raw;
}
