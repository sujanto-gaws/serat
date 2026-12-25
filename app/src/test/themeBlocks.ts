// The themes as styles/tokens.css declares them (#249; NFR-USE-03): one value per property per theme,
// by the cascade. Not imported by the app.

export type Declarations = Map<string, string>;

/** `selector { decls }` blocks, each with every `@` rule that encloses it. */
function rules(css: string): Array<{ media: string; selector: string; body: string }> {
  const code = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const out: Array<{ media: string; selector: string; body: string }> = [];
  const open: Array<{ prelude: string; from: number }> = [];
  let start = 0;
  for (const m of code.matchAll(/[{};]/g)) {
    if (m[0] === "{") open.push({ prelude: code.slice(start, m.index).trim(), from: m.index + 1 });
    if (m[0] === "}") {
      const { prelude, from } = open.pop()!;
      const media = open.map((o) => o.prelude).join(" ");
      if (!prelude.startsWith("@")) out.push({ media, selector: prelude, body: code.slice(from, m.index) });
    }
    start = m.index + 1;
  }
  return out;
}

export function declarations(body: string): Declarations {
  return new Map([...body.matchAll(/([a-z0-9-]+)\s*:\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
}

/** Every theme block present, keyed `[@media ]selector` (`light` for the base). Each is laid over the
 * unconditional `:root` blocks, then over the unconditional blocks of its own selector (a dark block inside an
 * `@media` is laid over dark). A block that sets only motion durations is not a theme. */
export function everyTheme(css: string): Map<string, Declarations> {
  const byKey = new Map<string, { selector: string; block: Declarations }>();
  for (const r of rules(css)) {
    const key = [r.media, r.selector].filter(Boolean).join(" ");
    const block = new Map([...(byKey.get(key)?.block ?? []), ...declarations(r.body)]);
    byKey.set(key, { selector: r.selector, block });
  }
  const light: Declarations = byKey.get(":root")?.block ?? new Map();
  const out = new Map([["light", light]]);
  for (const [key, { selector, block }] of byKey) {
    if (key === ":root" || [...block.keys()].every((p) => p.startsWith("--serat-duration-"))) continue;
    out.set(key, new Map([...light, ...(byKey.get(selector)?.block ?? []), ...block]));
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
