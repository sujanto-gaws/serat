# UI design artifacts (owner: frontend-designer)
- tokens.json — colors, spacing, typography scale
- tokens.css — the same tokens as `--serat-*` CSS custom properties, installed into app/src/styles/
- live-preview.css — reference stylesheet for editor typography (screens/editor.md, Live-preview typography)
- components.md — component inventory with variants/states
- screens/<screen>.md — per-screen spec: layout, states, responsive rules, a11y notes, REQ IDs served
- theming-study.md — study: light/dark/system modes, token architecture, contrast audit, Obsidian theme options, P2 task breakdown (task #227)
- tokens-themes.css — dark and System theme blocks plus light corrections; appended to tokens.css by theming-study task 6 (#239)
- theme-matrix.md — WCAG ratio for every text and component pair, light and dark (#239)
- query-block.md — spec of the rendered `sq` fence: states, view kinds, keyboard, and the diff from task #288 (#289)
