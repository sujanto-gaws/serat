// NFR-USE-01, FR-BIN-05, FR-VLT-12 (#403, #407; index-state-copy.md, "The strip when crowded"). jsdom computes no
// layout, so this checks that the rules are declared and worn, not what they look like: the cases of that
// section's Acceptance are looked at in a real engine.

import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = resolve(__dirname, "..");
const STYLE = readFileSync(join(SRC, "style.css"), "utf8");

const rule = (selector: string) =>
  new RegExp(`^${selector.replace(/[.[\]()*>]/g, "\\$&")} \\{([^}]*)\\}`, "m").exec(STYLE)?.[1] ?? "";

const vueFiles = (dir: string): string[] =>
  readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return vueFiles(path);
    return name.endsWith(".vue") ? [path] : [];
  });

const APP = readFileSync(join(SRC, "App.vue"), "utf8");
const FOOTER = APP.slice(APP.indexOf('<footer class="statusbar">'), APP.indexOf("</footer>"));

/** The components that render a fact of the strip: every one the footer uses, so a new one is checked too. */
const STRIP = [...FOOTER.matchAll(/<([A-Z]\w+)/g)].map(
  ([, name]) => new RegExp(`^import ${name} from "@/([^"]+\\.vue)";`, "m").exec(APP)![1],
);

/** Each start tag of a template, with the classes it is written with. */
const tags = (markup: string) =>
  [...markup.matchAll(/<([a-zA-Z][\w-]*)((?:\s+[^\s=/>]+(?:="[^"]*")?)*)\s*\/?>/g)].map(([, name, attributes]) => ({
    name,
    attributes,
    classes: /(?:^|\s)class="([^"]*)"/.exec(attributes)?.[1].split(/\s+/) ?? [],
  }));

const template = (file: string) => {
  const source = readFileSync(join(SRC, file), "utf8");
  return source.slice(source.indexOf("<template>"), source.lastIndexOf("</template>"));
};

describe("the status strip when crowded", () => {
  it("wraps, and lets a panel's text wrap", () => {
    expect(rule(".statusbar")).toContain("flex-wrap: wrap;");
    const panel = rule(".statusbar .strip-panel");
    for (const declaration of ["position: fixed;", "white-space: normal;", "overflow-y: auto;"]) {
      expect(panel).toContain(declaration);
    }
    // Below the compact width it spans the window: the selector must outrank a scoped `.x-panel[data-v]` width.
    expect(STYLE).toMatch(/^ {2}footer\.statusbar \.strip-panel \{\n {4}left: 0;\n {4}right: 0;\n {4}width: auto;/m);
  });

  // A panel is a dialog or an element named as one, whichever classes it has besides. One that is neither (no
  // role, no class ending in "-panel") would not be seen.
  it("every panel opened from it takes the shared rule", () => {
    const panels = STRIP.flatMap((file) =>
      tags(template(file))
        .filter((tag) => /\srole="dialog"/.test(tag.attributes) || tag.classes.some((name) => name.endsWith("-panel")))
        .map((tag) => ({ file, classes: tag.classes })),
    );
    // Named, so that a change in the markup cannot leave this passing with nothing checked.
    expect(panels.map((panel) => panel.file).sort()).toEqual([
      "extraction/ExtractionNotice.vue",
      "hydrate/NotLocalFiles.vue",
      "index/IndexUnavailable.vue",
      "index/SearchBehind.vue",
      "refused/RefusedNames.vue",
      "save/SaveFailureNotice.vue",
      "settings/SettingsNotice.vue",
    ]);
    for (const panel of panels) expect(panel.classes, panel.file).toContain("strip-panel");
  });

  it("every button in it has the 24px hit target", () => {
    // The footer's own buttons, and in each component those outside its panel, before it or after.
    const outside = (markup: string) =>
      markup.includes("<div") ? markup.split(/<div\b/)[0] + markup.slice(markup.lastIndexOf("</div>")) : markup;
    const buttons = [FOOTER, ...STRIP.map((file) => outside(template(file)))].flatMap((markup) =>
      tags(markup).filter((tag) => tag.name === "button"),
    );
    expect(buttons).toHaveLength(11);
    for (const button of buttons) expect(button.classes, button.attributes).toContain("strip-button");
    expect(rule(".statusbar button.strip-button")).toContain("min-height: 24px;");
    expect(rule(".statusbar button.strip-button")).toContain("min-width: 24px;");
  });

  it.each([
    ["refused/RefusedNames.vue", "refused-panel", "refused-head", "refused-list"],
    ["hydrate/NotLocalFiles.vue", "not-local-panel", "not-local-head", "not-local-rows"],
  ])("%s has one scroller in a short window, under a heading that stays", (file, panel, head, list) => {
    const source = readFileSync(join(SRC, file), "utf8");
    const short = /^@media \(max-height: 520px\) \{\n([\s\S]*?)^\}/m.exec(source)![1];
    const within = (name: string) => new RegExp(`^ {2}\\.${name} \\{([^}]*)\\}`, "m").exec(short)![1];
    expect(within(panel)).toContain("scroll-padding-top: 38px;");
    expect(within(head)).toContain("margin-inline: -12px;");
    expect(within(head)).toContain("position: sticky;");
    expect(within(head)).toContain("background: var(--serat-surface-overlay);");
    expect(within(list)).toContain("overflow: visible;");
    expect(within(list)).toContain("flex-shrink: 0;");
  });

  it("keeps room for the messages whether or not there is one", () => {
    expect(rule(".statusbar .marks")).toContain("flex: 1 1 12em;");
    expect(rule(".statusbar .marks")).toContain("min-height: 18px;");
  });
});
