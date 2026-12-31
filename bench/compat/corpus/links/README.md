# Link-target corpus (task #139; NFR-CMP-01, FR-NAV-04, FR-EDT-03, FR-NAV-01; ADR-0003)

Salvaged from the P0-era `bench/compat` skeleton (1a081c7), with its two wrong
premises corrected: Obsidian's block subpath is `#^id` (there is no bare `^id`),
and `[[Alias]]` is not a link target (aliases are quick-switcher candidates only,
architecture §9.2).

| File | Run by | Pins |
|---|---|---|
| heading-and-block-target.md | the link tests | the target: two headings, one `^block1` anchor |
| heading-block-link.md | `crates/serat-index/tests/compat_links.rs`, `crates/serat-parse/tests/compat_links.rs` | `#Heading`, `#^block1`, `#A#B` resolve to the base note; only the block form fills `dst_block_ref` |
| embeds.md, asset-image.png | the same two | `![[x.png]]`, `![[x.png\|300]]`, `![[note#Heading]]` resolve; width is display-only |
| alias-link.md, aliases-target.md | `compat_links.rs` (index) | `[[Ali]]`, `[[Target Alias]]` stay unresolved; `[[aliases-target]]` resolves |
| code-span-tag.md | `crates/serat-parse/tests/compat_links.rs` | a `#tag` or `[[link]]` inside an inline code span is not extracted (task #145); a real tag and link beside one still are |
| table-links.md | `crates/serat-parse/tests/compat_links.rs`, `crates/serat-index/tests/compat_links.rs` | `[[Note\|name]]` and `![[x.png\|100]]` in a table name the note and the asset, not `Note\` (task #408) |
| footnote-code.md | `crates/serat-parse/tests/compat_links.rs` | a `#tag` or `[[link]]` in code inside a footnote is not extracted (task #409) |
| link-reading.md | `crates/serat-parse/tests/compat_links.rs`, `crates/serat-index/tests/compat_links.rs` | architecture §9.3 ruling (task #415): the last `[[` opens a link, `\[[` and `\#` are text, `[[note^id]]` names the note and its block, a comment in a paragraph holds no link or tag |
| nested-list-links.md | `crates/serat-parse/tests/compat_links.rs` | one link per occurrence at every list depth (task #251) |
| callouts.md | `app/src/editor/calloutFold.test.ts` | `> [!tip]-` is a widget or source, never rewritten (C-01) |
