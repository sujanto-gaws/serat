# Theme matrix

Owner: **frontend-designer** · Task: #239 · Serves: NFR-USE-03, NFR-USE-02 · US-38

Every text/ground and component/ground pair in both themes. Method: WCAG 2.x relative luminance, the same formula as `app/src/styles/contrast.test.ts`; values are computed from `tokens.json`, not estimated. Thresholds: **4.5:1** for text (no large-text allowance is used), **3:1** for component boundaries, focus indicators and marks that carry state. All 61 text pairs and 42 component pairs pass in both themes. Ground names drop the `bg-` prefix (`app` is `bg-app`, `sunken` is `bg-surface-sunken`).

## Text (4.5:1)

| Foreground | Ground | Light | Dark | Use |
|---|---|---|---|---|
| text-primary | app | 16.00 | 15.14 |  |
| text-primary | surface | 17.65 | 14.35 |  |
| text-primary | sunken | 14.35 | 15.50 |  |
| text-primary | raised | 16.00 | 13.48 |  |
| text-primary | overlay | 17.65 | 12.55 |  |
| text-primary | selected | 14.50 | 10.05 |  |
| text-primary | selected-weak | 15.75 | 12.05 |  |
| text-primary | selection | 12.07 | 7.67 |  |
| text-primary | highlight | 14.35 | 8.79 |  |
| text-primary | accent-secondary-bg | 14.35 | 8.79 |  |
| text-primary | conflict-bg | 14.35 | 8.79 |  |
| text-secondary | app | 7.54 | 9.16 |  |
| text-secondary | surface | 8.32 | 8.68 |  |
| text-secondary | sunken | 6.77 | 9.38 |  |
| text-secondary | raised | 7.54 | 8.16 |  |
| text-secondary | overlay | 8.32 | 7.60 |  |
| text-secondary | selected | 6.83 | 6.09 |  |
| text-secondary | selected-weak | 7.43 | 7.29 |  |
| text-secondary | selection | 5.69 | 4.64 |  |
| text-secondary | highlight | 6.76 | 5.32 |  |
| text-secondary | accent-secondary-bg | 6.76 | 5.32 |  |
| text-secondary | conflict-bg | 6.76 | 5.32 |  |
| text-marker | surface | 8.32 | 8.68 |  |
| text-marker | sunken | 6.77 | 9.38 |  |
| text-marker | selection | 5.69 | 4.64 |  |
| text-link | app | 8.54 | 9.30 |  |
| text-link | surface | 9.42 | 8.81 |  |
| text-link | sunken | 7.66 | 9.52 |  |
| text-link | raised | 8.54 | 8.28 |  |
| text-link | overlay | 9.42 | 7.71 |  |
| text-link | selected | 7.74 | 6.17 |  |
| text-link | selected-weak | 8.41 | 7.40 |  |
| text-link | selection | 6.44 | 4.71 |  |
| text-link | highlight | 7.66 | 5.40 |  |
| unresolved-link | surface | 8.30 | 9.88 |  |
| unresolved-link | sunken | 6.75 | 10.67 |  |
| unresolved-link | raised | 7.52 | 9.28 |  |
| unresolved-link | overlay | 8.30 | 8.64 |  |
| unresolved-link | selected | 6.82 | 6.92 |  |
| unresolved-link | selected-weak | 7.41 | 8.30 |  |
| unresolved-link | selection | 5.67 | 5.28 |  |
| accent-interactive | app | 8.54 | 9.30 |  |
| accent-interactive | surface | 9.42 | 8.81 |  |
| accent-interactive | sunken | 7.66 | 9.52 |  |
| accent-interactive | raised | 8.54 | 8.28 |  |
| accent-interactive | overlay | 9.42 | 7.71 |  |
| accent-interactive | selected | 7.74 | 6.17 |  |
| accent-error | app | 5.51 | 8.21 |  |
| accent-error | surface | 6.08 | 7.78 |  |
| accent-error | sunken | 4.94 | 8.40 |  |
| accent-error | raised | 5.51 | 7.31 |  |
| accent-error | overlay | 6.08 | 6.80 |  |
| accent-error | selected | 4.99 | 5.45 |  |
| accent-error | accent-error-bg | 4.55 | 6.43 |  |
| text-primary | accent-error-bg | 13.21 | 11.86 |  |
| text-on-indigo | accent-interactive | 8.54 | 8.81 | primary and pressed button |
| text-on-indigo | accent-interactive-hover | 10.91 | 11.31 |  |
| text-on-indigo | accent-error | 5.51 | 7.78 | destructive button |
| text-on-indigo | accent-error-hover | 7.52 | 9.88 |  |
| titlebar-text | titlebar-bg | 8.54 | 10.91 |  |
| titlebar-text at 75% | titlebar-bg | 5.58 | 6.85 | vault name, 75% opacity |

## Components and marks (3:1)

| Foreground | Ground | Light | Dark | Use |
|---|---|---|---|---|
| border-input | app | 4.65 | 5.73 | form-control boundary |
| border-input | surface | 5.13 | 5.43 | form-control boundary |
| border-input | sunken | 4.17 | 5.87 | form-control boundary |
| border-input | raised | 4.65 | 5.10 | form-control boundary |
| border-input | overlay | 5.13 | 4.75 | form-control boundary |
| border-input | selected | 4.21 | 3.81 | form-control boundary |
| border-focus | app | 8.54 | 9.30 | focus ring |
| border-focus | surface | 9.42 | 8.81 | focus ring |
| border-focus | sunken | 7.66 | 9.52 | focus ring |
| border-focus | overlay | 9.42 | 7.71 | focus ring |
| border-focus | selected | 7.74 | 6.17 | focus ring |
| border-focus | accent-secondary-bg | 7.66 | 5.40 | focus ring inside a notice card |
| titlebar-text | titlebar-bg | 8.54 | 10.91 | focus ring on the title bar |
| accent-interactive | app | 8.54 | 9.30 | selection rail, pressed fill, fold glyph |
| accent-interactive | surface | 9.42 | 8.81 | selection rail, pressed fill, fold glyph |
| accent-interactive | overlay | 9.42 | 7.71 | selection rail, pressed fill, fold glyph |
| accent-interactive | selected | 7.74 | 6.17 | selection rail, pressed fill, fold glyph |
| unsaved-dot | app | 3.62 | 6.18 | unsaved dot |
| unsaved-dot | surface | 4.00 | 5.86 | unsaved dot |
| unsaved-dot | sunken | 3.25 | 6.33 | unsaved dot |
| unsaved-dot | overlay | 4.00 | 5.13 | unsaved dot |
| unsaved-dot | selected | 3.28 | 4.11 | unsaved dot |
| accent-secondary | app | 5.10 | 6.18 | sidecar dot, external-change dot, missing-subpath underline |
| accent-secondary | surface | 5.63 | 5.86 | sidecar dot, external-change dot, missing-subpath underline |
| accent-secondary | raised | 5.10 | 5.51 | sidecar dot, external-change dot, missing-subpath underline |
| accent-secondary | overlay | 5.63 | 5.13 | sidecar dot, external-change dot, missing-subpath underline |
| accent-secondary | selected | 4.62 | 4.11 | sidecar dot, external-change dot, missing-subpath underline |
| accent-secondary | selection | 3.85 | 3.13 | sidecar dot, external-change dot, missing-subpath underline |
| accent-secondary | highlight | 4.58 | 3.59 | sidecar dot, external-change dot, missing-subpath underline |
| accent-secondary | accent-secondary-bg | 4.58 | 3.59 | sidecar dot, external-change dot, missing-subpath underline |
| accent-error | app | 5.51 | 8.21 | refused-names dot |
| accent-error | surface | 6.08 | 7.78 | error outline |
| rule-quote | surface | 5.13 | 3.44 | quote rule |
| rule-quote | raised | 4.65 | 3.24 | quote inside a callout |
| conflict-border | conflict-bg | 3.25 | 3.59 | conflict notice edge |
| link underline | surface | 4.17 | 4.93 | link underline, 70% alpha |
| link underline | sunken | 3.74 | 5.18 | link underline, 70% alpha |
| link underline | raised | 3.95 | 4.75 | link underline, 70% alpha |
| link underline | overlay | 4.17 | 4.54 | link underline, 70% alpha |
| link underline | selected-weak | 3.92 | 4.39 | link underline, 70% alpha |
| link underline | selection | 3.41 | 3.16 | link underline, 70% alpha |
| link underline | highlight | 3.78 | 3.46 | link underline, 70% alpha |

## Exempt (listed so nobody mistakes them for passes)

WCAG exempts disabled controls and decoration that carries no information.

| Foreground | Ground | Light | Dark | Use |
|---|---|---|---|---|
| text-tertiary | app | 2.94 | 7.62 | disabled text only |
| text-tertiary | surface | 3.25 | 7.22 | disabled text only |
| text-tertiary | overlay | 3.25 | 6.32 | disabled text only |
| text-tertiary | selected | 2.67 | 5.06 | disabled text only |
| border-hairline | surface | 1.48 | 1.34 | divider |
| border-hairline | overlay | 1.48 | 1.18 | floating-layer edge |
| border-strong | surface | 2.03 | 2.12 | table header rule |

## Rules the ratios depend on

1. **`text-tertiary` is for disabled text and decorative marks only.** It is 3.25:1 on surface in light. Timestamps, counts, paths and result metadata use `text-secondary`.
2. **A selected row carries the 2px `accent-interactive` rail** (tree, overlays, search and backlink hits). The `selected` wash against its grounds is only 1.10 to 1.51:1, so it cannot be the sole cue (WCAG 1.4.11).
3. **Focus on the title bar uses `titlebar-text`,** not `border-focus`: the light ring is the same indigo as the bar.
4. **Text on an indigo or error fill is `text-on-indigo`,** which is paper in light and ink in dark. No component hard-codes paper there.
5. `accent-secondary` and `unsaved-dot` are never text colours.
6. **PDF pages stay white** (`surface-page`, both themes); what is inside the page is the document's, and outside this matrix. Images are never recoloured.

## Changes to the study's proposal, and why

| Pair that was under AA | Was | Fix |
|---|---|---|
| dark `text-on-indigo` (paper) on `accent-interactive` `#9DB8EA` (pressed and primary buttons read these two roles) | 1.82 | dark `text-on-indigo` is ink; no `indigo-500` fill, so no new role and no component edit |
| light `unresolved-link` `#9C4A3A` on `selection` | 4.15 | light `unresolved-link` is rust-600; dark is rust-200 |
| light brass-500 dots (`unsaved-dot`, `accent-secondary`) on `app` / `selected` (the tree) | 2.73 / 2.47 | light uses brass-600 (`unsaved-dot`) and brass-700 (`accent-secondary`); the brand mark keeps brass-500 |
| dark `border-input` neutral-500 on `selected` (rename field in a selected tree row) | 2.41 | dark `border-input` is neutral-400 |
| dark `text-tertiary` neutral-400 on `selected` | 3.81 | dark `text-tertiary` is `#A3A79F`, and rule 1 |
| light `text-tertiary` as text | 3.25 | rule 1 (the one use left after #230 is a disabled row) |
| light `rule-quote` neutral-400 on `raised` (a quote inside a callout) | 2.94 | light `rule-quote` is neutral-500 |
| link underline at 60% alpha on `highlight` (dark) and `selection` (both) | 2.72 to 2.95 | alpha is 70% in both themes |
| light `accent-secondary` brass-600 (missing-subpath underline) on `selection` | 2.73 | light `accent-secondary` is brass-700 |
| light focus ring on the title bar | 1.00 | rule 3 |

## `border-input` ratification

**Ratified: light `border-input` stays neutral-500 `#6B6F67`** (#230): 5.13:1 on surface, 4.65:1 on the app ground; neutral-400 would be 2.94:1 and fail. Dark is re-tokened to neutral-400 `#8C9088`.

## Resolved values

| Role | Light | Dark |
|---|---|---|
| bg-app | `#F3F4F1` | `#111314` |
| bg-surface | `#FFFFFE` | `#16191B` |
| surface-sunken | `#E7E8E4` | `#0E1011` |
| bg-overlay | `#FFFFFE` | `#20252A` |
| bg-selected | `#E4E9F2` | `#223457` |
| bg-selected-weak | `#EFF2F8` | `#1B2742` |
| bg-selection | `#CBD6EA` | `#2C4577` |
| surface-raised | `#F3F4F1` | `#1B1F22` |
| bg-highlight | `#F3E6D2` | `#4A3B22` |
| bg-pending-stripe | `#E7E8E4` | `#1B1F22` |
| border-hairline | `#D3D5CE` | `#2C3135` |
| border-strong | `#B4B7AE` | `#4C4F49` |
| border-input | `#6B6F67` | `#8C9088` |
| border-focus | `#24457E` | `#9DB8EA` |
| text-primary | `#16191B` | `#E7E8E4` |
| text-secondary | `#4C4F49` | `#B4B7AE` |
| text-tertiary | `#8C9088` | `#A3A79F` |
| text-marker | `#4C4F49` | `#B4B7AE` |
| rule-quote | `#6B6F67` | `#6B6F67` |
| text-on-indigo | `#F3F4F1` | `#16191B` |
| text-link | `#24457E` | `#9DB8EA` |
| accent-interactive | `#24457E` | `#9DB8EA` |
| accent-interactive-hover | `#1B3660` | `#BCD0F2` |
| accent-secondary | `#86602F` | `#C08A47` |
| accent-secondary-hover | `#6B4C24` | `#D3A266` |
| accent-secondary-bg | `#F3E6D2` | `#4A3B22` |
| accent-error | `#9C4A3A` | `#E39A89` |
| accent-error-hover | `#7E3A2C` | `#ECB5A8` |
| accent-error-bg | `#F1DAD3` | `#3E211B` |
| unsaved-dot | `#A5763A` | `#C08A47` |
| unresolved-link | `#7E3A2C` | `#ECB5A8` |
| conflict-bg | `#F3E6D2` | `#4A3B22` |
| conflict-border | `#A5763A` | `#C08A47` |
| scrim | `transparent` | `rgba(14,16,17,0.5)` |
| titlebar-bg | `#24457E` | `#1B3660` |
| titlebar-text | `#F3F4F1` | `#F3F4F1` |
| surface-page | `#FFFFFF` | `#FFFFFF` |
| surface-checker | `#E7E8E4` | `rgba(243,244,241,0.06)` |
