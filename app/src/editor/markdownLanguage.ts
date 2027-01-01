// architecture.md §9.3, "Decorations": "Parse. Lezer markdown through
// @codemirror/lang-markdown with the GFM extensions (tables, task lists,
// strikethrough, autolinks). Custom inline extensions for what Lezer
// lacks: footnotes, [[wikilink]], ![[embed]], ^block-id, key:: value, and
// ==highlight==. The parse is incremental, and it is time-sliced by
// CodeMirror, so a long note never parses on one keystroke."
//
// Why this does not call `markdown()` (NFR-PRF-01, §9.3 command registry):
//
//   - `markdown()` imports `@codemirror/lang-html` unconditionally (its
//     default `htmlTagLanguage`), which drags the JS and CSS grammars into
//     the startup bundle: boot.js grew 347 -> 592 KB (+78% gzip) with it.
//     The Markdown language itself needs none of that, so this module builds
//     the `Language` from `commonmarkLanguage.parser` directly (the same
//     thing `markdown()` does internally, minus HTML nested parsing). HTML
//     blocks stay raw source text, which is also what C-01 wants. Nested
//     code-fence languages are not loaded at startup; when they are wanted
//     they belong behind a `LanguageDescription` whose `load()` is a dynamic
//     `import()`, i.e. a lazy chunk.
//   - `markdown()` defaults `addKeymap: true`, which installs its own
//     high-precedence keymap (Enter, Backspace) that bypasses the command
//     registry. Nothing here adds a keymap; the two Markdown commands are
//     exported for `codemirrorSetup.ts` to register under Serat ids, so
//     `keymap.of` still appears in exactly one place (`CodeMirrorEditor.test.ts`
//     asserts the built state carries exactly one keymap entry).
//   - The paste-URL-as-link handler and the HTML-tag completion that
//     `markdown()` also bundles are not part of any P1 requirement and are
//     omitted with the HTML grammar they depend on.

import { commonmarkLanguage, deleteMarkupBackward, insertNewlineContinueMarkup } from "@codemirror/lang-markdown";
import { Language, LanguageSupport } from "@codemirror/language";
import { NodeProp, Tree } from "@lezer/common";
import { GFM, type MarkdownConfig, type MarkdownParser } from "@lezer/markdown";

import { seratInlineSyntax } from "@/editor/mdExtensions";

export { deleteMarkupBackward, insertNewlineContinueMarkup };

/** Set on the tree of a parse that failed: the whole text shows as plain (#398). */
export const unparsed = new NodeProp<boolean>({ perNode: true });

/**
 * A parse that throws answers with an empty document: the text shows as plain, and every keystroke is still
 * applied and saved (#398; NFR-REL-01, FR-EDT-01). Without it the throw ends the transaction that carried the
 * typing. A wrapper, so that it holds wherever the parse runs: a load, a key press, the background parse.
 */
const neverThrows: MarkdownConfig = {
  wrap: (inner, _input, _fragments, ranges) => ({
    advance() {
      try {
        return inner.advance();
      } catch (error) {
        console.warn("The Markdown parser failed; the text is shown as plain.", error);
        const from = ranges[0]!.from;
        const to = inner.stoppedAt ?? ranges[ranges.length - 1]!.to;
        const document = (commonmarkLanguage.parser as MarkdownParser).nodeSet.types.find((t) => t.name === "Document")!;
        return new Tree(document, [], [], Math.max(0, to - from), [[unparsed, true]]);
      }
    },
    get parsedPos() {
      return inner.parsedPos;
    },
    get stoppedAt() {
      return inner.stoppedAt;
    },
    stopAt: (pos) => inner.stopAt(pos),
  }),
};

/** An ATX heading on the first line behind a byte order mark, which the parser would take as text (#425). The
 * mark stays outside the heading. */
const headingBehindMark: MarkdownConfig = {
  parseBlock: [
    {
      name: "HeadingBehindMark",
      parse(cx, line) {
        const found = cx.lineStart === 0 ? /^(\uFEFF {0,3})(#{1,6})(?=[ \t]|$)/.exec(line.text) : null;
        if (!found) return false;
        const start = found[1]!.length;
        const textFrom = start + found[2]!.length;
        const closing = /[ \t]#+[ \t]*$/.exec(line.text.slice(textFrom));
        const textTo = closing ? textFrom + closing.index : line.text.length;
        const marks = [cx.elt("HeaderMark", start, textFrom)];
        const inline = cx.parser.parseInline(line.text.slice(textFrom, textTo), textFrom);
        if (closing) marks.push(cx.elt("HeaderMark", textTo + 1, textTo + 1 + closing[0].trim().length));
        const children = [marks[0]!, ...inline, ...marks.slice(1)];
        cx.addElement(cx.elt(`ATXHeading${found[2]!.length}`, start, line.text.length, children));
        cx.nextLine();
        return true;
      },
    },
  ],
};

/** The one Markdown language configuration used everywhere a Lezer parse of
 * a note happens: the live editor and the reveal-rule decorator. (The
 * preview renderer — split mode and embeds — uses `markdown-it` instead,
 * per §9.3's "three Markdown parsers" note; this module is not that one.) */
export function seratMarkdown(): LanguageSupport {
  const parser = (commonmarkLanguage.parser as MarkdownParser).configure([GFM, seratInlineSyntax, headingBehindMark, neverThrows]);
  return new LanguageSupport(new Language(commonmarkLanguage.data, parser, [], "markdown"));
}
