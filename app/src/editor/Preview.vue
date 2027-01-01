<!--
  The read-only rendered pane (architecture.md §9.3, FR-EDT-10): "the same
  markdown-it-rendered, sanitised output as embeds use ... Preview re-renders
  150ms after the last keystroke, scheduled in idle time ... a 5,000-line
  note never renders in one frame."

  Mounts sanitised, already-built DOM (`preview.ts` + `sanitize.ts`) via
  `appendChild`, never `v-html` — components.md §4's rule restated in
  `sanitize.ts`'s own header: nothing here re-parses untrusted markup a
  second time.

  External-link and wikilink clicks are never handled here directly: every
  anchor click is intercepted and `preventDefault()`-ed unconditionally
  (§9.3: "Internal wikilinks never navigate the webview... nothing ever
  opens one automatically"), and re-emitted as a typed event so the
  component that knows how to open a link (system browser via the opener
  capability, or the wikilink router) can — this file has no opinion on
  either.
-->
<script lang="ts">
import type { EmbedHost } from "@/hydrate/onlineEmbed";

/** What split preview needs to stand a placeholder where an online-only embed is (FR-VLT-12). */
export interface PreviewEmbeds {
  host: EmbedHost;
  /** Vault path of an embed target as written; null where the vault has no such file; undefined where that is not
   * known yet (no answer, or one from before the index was ready). */
  resolve(target: string): Promise<string | null | undefined>;
  /** The same for the address of `![alt](address)`, which is not read as a wikilink's target (#459). */
  picture?(address: string): Promise<string | null | undefined>;
}
</script>

<script setup lang="ts">
import "@/hydrate/onlineEmbed.css";

import type { Text } from "@codemirror/state";
import { onBeforeUnmount, ref, watch } from "vue";

import { addressTooltip, readAddress } from "@/editor/address";
import { isImagePath, isImageTarget } from "@/editor/assetUrl";
import { readLink } from "@/editor/linkText";
import { clickFollowed, describeLink, keyboardFocus, type FollowHost } from "@/editor/follow";
import { chunkMarkdownSource, renderMarkdownToFragment } from "@/editor/preview";
import { canName, fileName, markText, outsideMarkText, pictureAddress } from "@/editor/pictureAddress";
import { plainHeadingText } from "@/overlays/headingTarget";
import { embedMark, imageNotLoaded, mountEmbed, probeEmbed, type MountedEmbed } from "@/hydrate/onlineEmbed";

const props = defineProps<{
  /**
   * Either the text or the immutable CodeMirror `Text` snapshot. A `Text` is
   * stringified only inside the debounced render (#171, NFR-PRF-02): the
   * per-keystroke path must not pay O(doc) for a preview that has not yet
   * been asked to render.
   */
  source: string | Text;
  /** ms after the last change before a re-render starts (§9.3: 150ms). */
  debounceMs?: number;
  embeds?: PreviewEmbeds;
  /** Counts the index's changes: files not found so far are asked about again when it moves. */
  revision?: number;
  /** Where to stand after the next render: the top, or the heading or block a followed link names. */
  place?: { subpath: string | null } | null;
  /** For the tooltips of wikilinks. */
  links?: FollowHost;
}>();

const emit = defineEmits<{
  "external-link-click": [url: string];
  "wikilink-click": [target: string];
}>();

const container = ref<HTMLDivElement | null>(null);
let debounceTimer: ReturnType<typeof setTimeout> | null = null;
let renderToken = 0;

let mounted: MountedEmbed[] = [];

/** The lookups of this render that have no path yet, each to be run again after an index change. */
let waiting: Array<() => void> = [];
watch(
  () => props.revision,
  () => {
    const again = waiting;
    waiting = [];
    for (const ask of again) ask();
  },
);

function releaseEmbeds(): void {
  for (const embed of mounted) embed.destroy();
  mounted = [];
  waiting = [];
}

/**
 * Looks up a file with `ask`, and again after each index change until it has a path (#452; for any embed of a
 * file, `![..](..)` included). `found` draws it; `missing` says that it has none, and is not called while there is
 * no answer.
 */
async function findFile(ask: () => Promise<string | null | undefined>, token: number, found: (path: string) => void, missing: () => void): Promise<void> {
  const asked = props.revision;
  const path = await ask();
  if (token !== renderToken) return;
  if (path) return found(path);
  if (path === null) missing();
  const again = (): void => void findFile(ask, token, found, missing);
  if (props.revision === asked) waiting.push(again);
  else again(); // the index changed while this was being asked
}

/**
 * Fills an embed's span (#452; FR-EDT-02, FR-EDT-03, FR-BIN-01; ADR-0004). An image is drawn as in the live
 * preview: the same `serat-asset:` address, and the same marker while its file is online only. Anything else is
 * a link to it, or that marker. Nothing here downloads, and a note's content is not shown in place.
 */
function fillEmbed(span: HTMLElement, token: number): void {
  const target = span.getAttribute("data-embed-placeholder") ?? "";
  const image = isImageTarget(target);
  // Inside a link the name stays text: the pane has no link in a link.
  if (!image && !span.closest("a")) {
    const a = document.createElement("a");
    a.href = "#";
    a.setAttribute("data-wikilink", target);
    a.textContent = span.textContent;
    span.replaceChildren(a);
  }
  const embeds = props.embeds;
  if (!embeds) return;
  const label = readLink(target).note || target;
  const drawn = { label: image ? label : target, mark: label };
  void findFile(
    () => embeds.resolve(target),
    token,
    (path) => void decorateEmbed(embeds, span, image, path, drawn, token),
    () => {
      if (image) span.replaceChildren(imageNotLoaded(label));
    },
  );
}

/** Fills the span of `![alt](address)` (#459; FR-EDT-10, NFR-SEC-01): the alt text stands until the address has
 * been looked up. One that is outside the vault is marked at once and never sent. */
function fillPicture(span: HTMLElement, token: number): void {
  const address = span.getAttribute("data-serat-picture") ?? "";
  const alt = span.textContent ?? "";
  const shown = markText(alt, address);
  const mark = (node: HTMLElement): void => span.replaceChildren(node);
  const outside = pictureAddress(address);
  if (outside !== "vault") return mark(embedMark(outsideMarkText(outside, shown)));
  if (!canName(address)) return mark(imageNotLoaded(shown));
  // Until the answer is final: plain text, the address where there is no alt text.
  span.textContent = shown;
  const embeds = props.embeds;
  if (!embeds?.picture) return;
  const ask = embeds.picture;
  void findFile(
    () => ask(address),
    token,
    (path) => {
      if (!isImagePath(path)) return mark(imageNotLoaded(shown));
      void decorateEmbed(embeds, span, true, path, { label: alt || fileName(path), mark: shown }, token);
    },
    () => mark(imageNotLoaded(shown)),
  );
}

async function decorateEmbed(
  embeds: PreviewEmbeds,
  span: HTMLElement,
  image: boolean,
  path: string,
  { label, mark }: { label: string; mark: string },
  token: number,
): Promise<void> {
  // Asked before anything is requested: an online-only file gets its marker and no `<img>`.
  if (!embeds.host.store.embeds[path]) await probeEmbed(embeds.host, path);
  if (token !== renderToken || (!image && !embeds.host.store.embeds[path])) return;
  const original = Array.from(span.childNodes, (node) => node.cloneNode(true));
  const content = (): Node => {
    const fragment = document.createDocumentFragment();
    fragment.append(...original.map((node) => node.cloneNode(true)));
    return fragment;
  };
  const kind = image ? "image" : path.toLowerCase().endsWith(".pdf") ? "pdf" : "file";
  const width = span.getAttribute("data-embed-width");
  const embed = mountEmbed({ path, label, mark, kind, content, width }, embeds.host);
  mounted.push(embed);
  span.replaceChildren(embed.dom);
  standAgain();
}

const idleSchedule: (cb: () => void) => void =
  typeof requestIdleCallback === "function" ? (cb) => requestIdleCallback(cb) : (cb) => setTimeout(cb, 0);

function asWritten(chunk: string): DocumentFragment {
  const fragment = document.createDocumentFragment();
  const source = document.createElement("pre");
  source.textContent = chunk;
  fragment.append(source);
  return fragment;
}

async function renderNow(input: string | Text): Promise<void> {
  const token = ++renderToken;
  const source = typeof input === "string" ? input : input.toString();
  const host = container.value;
  if (!host) return;

  const chunks = chunkMarkdownSource(source);
  // A part that cannot be rendered is shown as it is written, and the rest of the note is drawn.
  const rendered = await Promise.all(chunks.map((chunk) => renderMarkdownToFragment(chunk).catch(() => asWritten(chunk))));
  if (token !== renderToken || !container.value) {
    return; // superseded by a later render, or unmounted mid-flight
  }
  releaseEmbeds();
  host.innerHTML = "";
  // The place is looked for in this render only, and not once a newer source is waiting for its own.
  const drawing = sources;
  let index = 0;
  const appendNext = (): void => {
    if (token !== renderToken || !container.value) return;
    if (index >= rendered.length) return;
    const spans = Array.from(rendered[index].querySelectorAll<HTMLElement>("[data-embed-placeholder]"));
    for (const span of spans) fillEmbed(span, token);
    for (const span of rendered[index].querySelectorAll<HTMLElement>("[data-serat-picture]")) fillPicture(span, token);
    const anchors = Array.from(rendered[index].querySelectorAll("a"));
    container.value.appendChild(rendered[index]);
    // A dragged link would be a drag of its address, not a selection from where it was pressed.
    for (const a of anchors) {
      a.draggable = false;
      // Over whatever title the note wrote: what is shown is what would be handed to the system.
      if (a.getAttribute("data-external") !== "true") continue;
      const address = readAddress(a.getAttribute("href") ?? "");
      a.removeAttribute("title");
      try {
        if (address.kind === "web") a.title = addressTooltip(address.href);
      } catch {
        /* a hint that fails costs the hint, not the rest of the note */
      }
    }
    index += 1;
    const whole = index >= rendered.length;
    if (drawing === sources) {
      if (whole) stale = false;
      standAtPlace(whole);
    }
    if (index < rendered.length) {
      idleSchedule(appendNext);
    }
  };
  appendNext();
}

let pendingPlace: { subpath: string | null } | null = null;
/** The pane does not show the current source yet: a place is looked for once it does. */
let stale = true;
/** Counts the sources given. */
let sources = 0;
watch(
  () => props.place,
  (place) => (pendingPlace = place ?? null),
  { immediate: true },
);

/** Stands at the place asked for. With the whole note `rendered`, a place it does not have is forgotten, so that
 * later typing scrolls nothing. */
function standAtPlace(rendered: boolean): void {
  const host = container.value;
  if (!host || !pendingPlace) return;
  const { subpath } = pendingPlace;
  if (subpath === null) {
    host.scrollTop = 0;
    pendingPlace = null;
    return;
  }
  const fold = (text: string): string => plainHeadingText(text).replace(/[A-Z]/g, (c) => c.toLowerCase());
  const found = subpath.startsWith("^")
    ? [...host.querySelectorAll("p, li, td")].find((el) => el.textContent?.trimEnd().endsWith(subpath))
    : [...host.querySelectorAll("h1, h2, h3, h4, h5, h6")].find((el) => fold(el.textContent ?? "") === fold(subpath.split("#").pop()!));
  if (found) standAt(found);
  if (found || rendered) pendingPlace = null;
}

/** The element last stood at, kept there while pictures above it arrive, until the person does something. */
let standing: Element | null = null;
const GESTURES = ["wheel", "touchstart", "pointerdown", "keydown"] as const;

function standAt(element: Element): void {
  letGo();
  standing = element;
  for (const type of GESTURES) window.addEventListener(type, letGo, { capture: true, passive: true });
  element.scrollIntoView?.({ block: "center" });
}

function letGo(): void {
  standing = null;
  for (const type of GESTURES) window.removeEventListener(type, letGo, { capture: true });
}

/** A picture loaded, failed or got its marker. Next frame: a failed one is replaced after this runs. */
function standAgain(): void {
  if (!standing) return;
  requestAnimationFrame(() => {
    if (standing?.isConnected) standing.scrollIntoView?.({ block: "center" });
  });
}
// A jump within the note renders nothing.
watch(
  () => props.place,
  () => {
    // Another note is still to be drawn: what is in the pane is the old one.
    if (props.place?.subpath != null && !stale) standAtPlace(true);
  },
  { flush: "post" },
);

function scheduleRender(source: string | Text): void {
  stale = true;
  letGo();
  sources += 1;
  if (debounceTimer) clearTimeout(debounceTimer);
  debounceTimer = setTimeout(() => {
    void renderNow(source);
  }, props.debounceMs ?? 150);
}

watch(
  () => props.source,
  (source) => scheduleRender(source),
  { immediate: true },
);

onBeforeUnmount(() => {
  if (debounceTimer) clearTimeout(debounceTimer);
  renderToken += 1; // invalidate any in-flight render
  releaseEmbeds();
  letGo();
});

let down: MouseEvent | null = null;

/** A held `↵` on a focused link would click it again and again. */
function onContainerKey(event: KeyboardEvent): void {
  if (event.repeat && event.key === "Enter") event.preventDefault();
}

function onContainerDown(event: MouseEvent): void {
  down = event;
}

function onContainerClick(event: MouseEvent): void {
  const target = event.target as HTMLElement | null;
  const anchor = target?.closest("a");
  if (!anchor) return;
  // Never let the webview navigate on a rendered link, of any kind
  // (§9.3) — every anchor click is prevented unconditionally, then routed
  // by data attribute. `auxclick` (middle/other buttons) is intercepted
  // too: it would otherwise open the href in a new webview window.
  event.preventDefault();
  const from = down;
  down = null;
  // A button inside a link (an online-only embed's Download) does its own work and follows nothing.
  if (target?.closest("button")) return;
  // Only a primary click opens: not with Shift or Alt, not the second of a double click, not after a drag.
  if (event.type === "auxclick" || event.button !== 0 || event.shiftKey || event.altKey || event.detail > 1) return;
  if (event.detail > 0 && from && Math.hypot(event.clientX - from.clientX, event.clientY - from.clientY) > 4) return;
  const wikilinkTarget = anchor.getAttribute("data-wikilink");
  if (wikilinkTarget !== null) {
    if (event.detail > 0) clickFollowed();
    emit("wikilink-click", wikilinkTarget);
    return;
  }
  // A dropped address left only its kind: any other scheme, or a Markdown link to a note (#437), which an
  // in-page `#` link of the note's own is too.
  const external = anchor.getAttribute("data-external");
  const dropped = anchor.getAttribute("data-refused") ?? (external === "false" ? "path" : null);
  const stand = dropped === null ? null : dropped === "scheme" ? "refused:" : "#";
  const address = external === "true" ? anchor.getAttribute("href") : stand;
  if (!address) return;
  if (event.detail > 0) clickFollowed();
  emit("external-link-click", address);
}

/** A web link that has the keyboard shows its address. */
function onContainerFocus(event: FocusEvent): void {
  onContainerPoint(event);
  const anchor = event.target as Element;
  if (anchor.getAttribute("data-external") !== "true" || !keyboardFocus(anchor)) return;
  const address = readAddress(anchor.getAttribute("href") ?? "");
  if (address.kind === "web") props.links?.focused(address.href);
}

function onContainerBlur(event: FocusEvent): void {
  if ((event.target as Element).getAttribute("data-external") === "true") props.links?.focused(null);
}

/** A wikilink says where it leads when it is pointed at or focused. */
function onContainerPoint(event: Event): void {
  const anchor = (event.target as Element | null)?.closest?.("a[data-wikilink]") as HTMLAnchorElement | null;
  if (!anchor || !props.links) return;
  const target = anchor.getAttribute("data-wikilink")!;
  void describeLink(props.links, { kind: "wiki", target, isEmbed: false }).then((told) => {
    if (!told) return;
    anchor.title = told.text;
    anchor.style.cursor = told.opens ? "" : "text";
  });
}

defineExpose({ renderNow: () => renderNow(props.source) });
</script>

<template>
  <div
    ref="container"
    class="serat-preview serat-prose"
    data-testid="serat-preview"
    @mousedown="onContainerDown"
    @click="onContainerClick"
    @keydown="onContainerKey"
    @auxclick="onContainerClick"
    @load.capture="standAgain"
    @error.capture="standAgain"
    @mouseover="onContainerPoint"
    @focusin="onContainerFocus"
    @focusout="onContainerBlur"
  ></div>
</template>
