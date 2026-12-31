# Screen: Binary viewers — PDF (page navigation) and image (zoom)

Serves: FR-BIN-11, FR-BIN-12, FR-NAV-08, FR-BIN-06, FR-BIN-19 · US-05, US-19, US-20
Design basis: ADR-0017 (`serat-asset://` scheme, range requests, per-response CSP), architecture.md §7.4

Both viewers open in the same pane an editor tab would occupy — a PDF or image is a tab like any note, not a separate window — and both read bytes exclusively through the `serat-asset://` scheme (ADR-0017), never through `read_file`. If the asset has a sidecar (ADR-0005/§7.4), its metadata shows in a collapsible header above the viewer surface rather than a separate pane, keeping "one entry, one thing" consistent with the tree's fold (`file-tree.md`).

## PDF viewer (FR-BIN-11)

```
┌ tab: contract.pdf ● metadata ──────────────────────────────┐
│ ◂  Page [ 4 ] of 18   ▸     100% ▾   Fit width ▾   🔍       │  toolbar
├───────────────────────────────────────────────────────────┤
│                                                               │
│                     (rendered page, bg-surface-sunken)       │
│                                                               │
├───────────────────────────────────────────────────────────┘
```

- Both themes (#239): the PDF page stays white (`surface-page`) on a `surface-sunken` stage; the page is never inverted or filtered. Images are never recoloured; the alpha checkerboard is `surface-checker`.
- Toolbar: previous/next page buttons; a **mono, editable page field** — typing a number and pressing `Enter` jumps directly (the literal acceptance criterion: "when a page number is entered, then the viewer navigates to that page"); page count in `text-secondary`; zoom percentage and fit-width/fit-page as a segmented control (not a slider — page-fit modes are discrete states, a slider implies continuous values that aren't meaningful here).
- Rendered via pdf.js (bundled, no network, no `'unsafe-eval'` in the CSP per ADR-0017 Amendment 1; pdf.js 6 has no `isEvalSupported` option), loading pages incrementally through span requests to `read_asset_range` (the PDF transport on every platform, ADR-0017 Amendment 1) — the toolbar's page field is responsive even before the whole document has downloaded, because only the requested page's bytes are fetched.
- Text selection is native pdf.js text-layer selection; copy works normally; no custom selection UI is designed here beyond what pdf.js already provides, since FR-BIN-11's acceptance criterion is page navigation, and text selection is stated as a capability, not a bespoke interaction to design.
- A hit that arrives from the search panel with a page locator (P2, FR-NAV-08) lands through the same page jump, also when that PDF is already open. The rest is in *Arriving from a search hit* below.
- **Links in the PDF itself** (annotation link objects to external `http(s)://` URLs, which pdf.js exposes) follow the same rule as an editor link: hovering shows the URL in a tooltip, and only an explicit click opens it, in the system default browser, never inside the app window or as a navigation of the viewer tab. Nothing in the PDF's annotation layer is prefetched or resolved ahead of a click (NFR-SEC-01). Internal PDF links (a table of contents entry, a cross-reference to another page) navigate within the same viewer tab, since that's page navigation, not leaving the app.

### States
| State | Presentation |
|---|---|
| Loading first page | A single skeleton page outline (`bg-surface-sunken` rectangle at the page's aspect ratio once known from the PDF header, else a fixed placeholder) — no spinner-in-a-circle, consistent with the rest of the system's restraint around loading chrome. |
| Page loaded | As drawn above. |
| Jump to out-of-range page number | Field reverts to the current page with a brief `accent-error` outline flash (120ms) rather than a dialog — a wrong page number is corrected in place, not treated as an error worth interrupting for. |
| File replaced on disk mid-view (ADR-0017's `ETag`/`If-Range` restart; for a PDF, the transport's validator check, Amendment 1) | The viewer silently restarts the load for the affected range; if the visible page's bytes were affected, a small `text-secondary` note appears at the top of the page (required information — the user needs to know a page they might already be reading has changed underneath them — so it gets the higher-contrast token, not `text-tertiary`): "This file changed on disk — showing the latest version," non-blocking, auto-dismissing after 4s. |
| A PDF page with a JPEG 2000 (JPX) image (ADR-0017 Amendment 1, `useWasm: false`) | P1 known gap: the image area renders blank, and the rest of the page (text, vector art, other images) renders normally. No error and no badge. pdf.js has no non-WebAssembly JPX decoder, and the CSP has no `'wasm-unsafe-eval'`. |
| A PDF that uses a CJK CMap, or relies on a non-embedded standard font (ADR-0017 Amendment 1 item 6) | **P1 known gap, recorded under item 6's merge condition: cMaps and standard fonts are not shipped** (`app/src/viewers/pdfEngine.ts` passes `cMapUrl`, `standardFontDataUrl` as `null`). Text that needs a CMap renders as boxes or not at all; text in a non-embedded standard font renders in a substitute with wrong widths and glyphs. No error and no badge: pdf.js does not report it. **Closed by P1 #127**, one change: copy `pdfjs-dist/cmaps/` and `pdfjs-dist/standard_fonts/` into the bundle; pass `cMapUrl`, `cMapPacked: true` and `standardFontDataUrl` as same-origin relative URLs; add `'self'` to the app CSP's `connect-src` (today it has none, so the fetches would be blocked; ADR-0017 Amendment 2, task #115), changing `tauri.conf.json` and the pinned string and `connect-src` assert in `security_config.rs` together; update item 4 of `docs/05-testing/no-network-evidence.md` and T-02's note in the threat model. Its test is the one in ADR-0017 §Tested against: a CJK PDF and a standard-font PDF load from `'self'` and make no other request, on all three engines. |
| Extraction/search unavailable for this PDF (P2 concern, not P1) | Not shown in P1 — no "not searchable yet" badge is specified here since content extraction is out of scope for this task; noted so it isn't accidentally designed twice when P2 picks it up. |
| Range requests unsupported by the platform webview (ADR-0017's named WebKitGTK/WKWebView risk) | **PDFs are unaffected:** they always load through `read_asset_range` (ADR-0017 Amendment 1), span by span, on every platform, so the PDF viewer has one loading behaviour everywhere. The open 206 question now affects **images only**. Where a webview does deliver the scheme's responses, an image loads by `<img src="serat-asset://…">`. Where it does not, the image is read with `read_asset_range` and shown from a `blob:` URL. The two look the same, so there is no different UI. |

### Keyboard map
| Action | Binding |
|---|---|
| Next / previous page | `→` / `←` (also `PageDown`/`PageUp`), when focus is in the viewer and not in the page field |
| Jump to page field | `⌘` `G` |
| Confirm typed page | `↵` |
| Zoom in / out | `⌘` `+` / `⌘` `-` |
| Fit width / fit page | `⌘` `0` toggles between the two fit modes |
| Find in this PDF (text-layer only, P1) | `⌘` `F` — **this is pdf.js's own built-in find bar**, with its own default binding, not a control Serat designs or registers in the command registry. It highlights matches in the currently-loaded page's text layer — scoped to loaded pages only in P1, since full-document PDF text search is P2's FR-BIN-05/06. Because it's scoped to the PDF viewer's own focus context, it doesn't collide with any Serat-registered `⌘F` elsewhere (see the master table, `components.md` §7). |

## Image viewer (FR-BIN-12)

```
┌ tab: diagram.png ─────────────────────────────────────────┐
│  100% ▾   Fit ▾   ⤢ Actual size            🔍 −  ▬▬●▬  +   │  toolbar
├───────────────────────────────────────────────────────────┤
│               ░░░ checkerboard behind transparency ░░░      │
│                        (image, centred)                     │
└───────────────────────────────────────────────────────────┘
```

- Toolbar: zoom percentage (mono, editable — type a number, `Enter` applies), fit/actual-size buttons, and a zoom slider for continuous adjustment (unlike the PDF's discrete fit modes, a slider is appropriate here because zoom on an image genuinely is continuous).
- **Rendering, for every format including SVG**: a plain `<img src="serat-asset://…">`, and nothing else. This holds regardless of format — an SVG opened in this viewer is still an `<img>`, never loaded as a document, never as `<object>`/`<iframe>`/inline markup — which is exactly the containment ADR-0017 §6 already specifies for the scheme's own per-response CSP (`sandbox`), stated here again because it's this screen's job to not undermine it by choosing a different embedding element.
- Pan by drag when zoomed beyond fit; scroll-wheel + modifier (`⌘`+scroll, or pinch on trackpad) zooms toward the cursor position, not the image centre — a small but real usability point ("scales without leaving the app" is the letter of FR-BIN-12; zooming toward the cursor is what makes that pleasant rather than merely present).
- Transparent images show the checkerboard backdrop (components.md §4) — the only textured background in the system, because it's information.

### States
| State | Presentation |
|---|---|
| Loading | Same skeleton-rectangle convention as the PDF viewer, sized to the image's declared dimensions where known. |
| Loaded, fit-to-pane | Default on open. |
| Zoomed | Pan cursor (grab/grabbing) replaces the default cursor over the image. |
| Unsupported/corrupt image format | A plain message in place of the canvas: "This image couldn't be displayed" with the file's MIME type shown in `mono`/`micro` beneath it, plus a "Reveal in file tree" action — never a broken-image glyph, which looks like a bug rather than a stated fact. |
| File replaced on disk mid-view | Same non-blocking notice pattern as the PDF viewer. |

### Keyboard map
| Action | Binding |
|---|---|
| Zoom in / out | `⌘` `+` / `⌘` `-` |
| Fit / actual size | `⌘` `0` toggles |
| Reset pan to centre | `⌘` `⇧` `0` |

Both keyboard maps above are subsets of the single authoritative binding set in `components.md` §7.

## Arriving from a search hit (FR-NAV-08, FR-BIN-06, FR-BIN-19)

Ruled in architecture.md §4.5 *Ruling (task #363)*. The wording of a place is the table in `search-panel.md`, *Hits in binaries*.

**Formats with no viewer** (DOCX, PPTX, XLSX, CSV, EPUB, EML) open this pane, never the editor:

```
  This file type can't be previewed.
  <MIME type>
  Match in: Sheet “Q3”, cells A1:D50
```

| Case | The pane shows | The pane's accessible name |
|---|---|---|
| Hit with a place | `Match in: <place>` | `<file>, match in <place>` |
| Unreadable locator | `Place in the file not known`, with the heading path after it if there is one, and no `Match in:` | `<file>, place in the file not known` |
| Property-only hit | No place line | `<file>` |
| The file is online only | The above, then `Stored online only` and a `Download` button | As above |

The place line wraps. A second hit in the file already open replaces the line in place.

**Online only.** Opening the hit downloads nothing, because the pane needs no bytes. The pane still says where the file is and offers `Download`, as the placeholder for an embed of the same file does (`online-only-files.md`). `Download` is in the `Tab` order, at least 24px high. It runs the ordinary download, with that screen's progress, `Cancel` and failure states, and ends back on this pane with the same hit.

**A PDF opened from a hit and then freed under the viewer** shows the online-only pane. After `Download` it opens at the hit's page again, not at the page last read, and at the last page if it is now shorter. A PDF that changed on disk but stayed local keeps the page being read (*States*, above).

**Approximate.** A file that changed, or was not checked, gets the status-strip message in `search-panel.md`; the pane adds no second notice.

## Responsive rules

- Both viewers' toolbars collapse secondary controls (fit-mode label, page-count text) behind their icons below `breakpoint-compact`, keeping only the page/zoom field and the primary navigation arrows visible — the same discipline as the rest of the shell rather than a viewer-specific rule.
- Viewer panes never introduce their own horizontal scrollbar at the pane level; pan/zoom is the interaction, not page-level scroll, to avoid two competing scroll mechanisms.

## Accessibility

- Page/zoom fields are real `<input type="number">`-equivalent controls with labels ("Page", "Zoom percent"), reachable by `Tab`, not canvas-drawn text.
- pdf.js's text layer provides selectable, screen-reader-navigable text for PDFs with an extracted text layer already (most digitally-produced PDFs); scanned PDFs with no text layer are announced as "Image-only PDF, page N of M" rather than silently offering nothing.
- Images require alt text to be meaningfully accessible; P1 has no OCR/description mechanism, so the accessible name falls back to the filename — stated here rather than left implicit, since it is a known, honest limitation rather than an oversight.

## Design question for the architect

**Answered (ADR-0017 §Fallback and Amendment 1, task #94):** PDFs no longer depend on the 206 question. They always load through `read_asset_range` with a custom `PDFDataRangeTransport`, one span per visible page and never the whole file, so the incremental shape below holds on every platform. A real progress indicator driven by fetched spans against `bytes` is available everywhere. The open consultation now concerns images only (`<img>` from the scheme, or `read_asset_range` and `blob:`). The original question is kept below for the record.

ADR-0017 names an open consultation with tauri-app-dev on whether WebKitGTK/WKWebView honour 206 range responses from a custom scheme, with an IPC-bytes fallback "for PDFs only" as the contingency. This spec treats that as a transport-level seam invisible to the UI (see the state row above), which only holds if the fallback truly preserves incremental page loading behaviour (i.e., it still serves one page's bytes rather than the whole file up front) — if the IPC fallback instead has to fetch the full PDF before the first page can render, that changes the loading state design here (a real progress state would be needed instead of the current single-skeleton-page treatment) and I'd want to know which of those two shapes to design for once ADR-0017 settles.
