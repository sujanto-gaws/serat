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
  /** Vault path of an embed target as written, or null. */
  resolve(target: string): Promise<string | null>;
}
</script>

<script setup lang="ts">
import "@/hydrate/onlineEmbed.css";

import type { Text } from "@codemirror/state";
import { onBeforeUnmount, ref, watch } from "vue";

import { chunkMarkdownSource, renderMarkdownToFragment } from "@/editor/preview";
import { mountEmbed, probeEmbed, type MountedEmbed } from "@/hydrate/onlineEmbed";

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
}>();

const emit = defineEmits<{
  "external-link-click": [url: string];
  "wikilink-click": [target: string];
}>();

const container = ref<HTMLDivElement | null>(null);
let debounceTimer: ReturnType<typeof setTimeout> | null = null;
let renderToken = 0;

let mounted: MountedEmbed[] = [];

function releaseEmbeds(): void {
  for (const embed of mounted) embed.destroy();
  mounted = [];
}

/** Stands the placeholder in an embed's span if its file is online only. Downloads nothing. */
async function decorateEmbed(span: HTMLElement, token: number): Promise<void> {
  const embeds = props.embeds;
  if (!embeds) return;
  const target = span.getAttribute("data-embed-placeholder") ?? "";
  const path = await embeds.resolve(target);
  if (!path || token !== renderToken) return;
  if (!embeds.host.store.embeds[path]) await probeEmbed(embeds.host, path);
  if (token !== renderToken || !embeds.host.store.embeds[path]) return;
  const original = Array.from(span.childNodes, (node) => node.cloneNode(true));
  const content = (): Node => {
    const fragment = document.createDocumentFragment();
    fragment.append(...original.map((node) => node.cloneNode(true)));
    return fragment;
  };
  const kind = path.toLowerCase().endsWith(".pdf") ? "pdf" : "file";
  const embed = mountEmbed({ path, label: target, kind, content }, embeds.host);
  mounted.push(embed);
  span.replaceChildren(embed.dom);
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
  let index = 0;
  const appendNext = (): void => {
    if (token !== renderToken || !container.value) return;
    if (index >= rendered.length) return;
    const spans = Array.from(rendered[index].querySelectorAll<HTMLElement>("[data-embed-placeholder]"));
    container.value.appendChild(rendered[index]);
    for (const span of spans) void decorateEmbed(span, token);
    index += 1;
    if (index < rendered.length) {
      idleSchedule(appendNext);
    }
  };
  appendNext();
}

function scheduleRender(source: string | Text): void {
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
});

function onContainerClick(event: MouseEvent): void {
  const target = event.target as HTMLElement | null;
  const anchor = target?.closest("a");
  if (!anchor) return;
  // Never let the webview navigate on a rendered link, of any kind
  // (§9.3) — every anchor click is prevented unconditionally, then routed
  // by data attribute. `auxclick` (middle/other buttons) is intercepted
  // too: it would otherwise open the href in a new webview window. Only a
  // primary click activates a link.
  event.preventDefault();
  if (event.type === "auxclick" || event.button !== 0) return;
  const wikilinkTarget = anchor.getAttribute("data-wikilink");
  if (wikilinkTarget !== null) {
    emit("wikilink-click", wikilinkTarget);
    return;
  }
  if (anchor.getAttribute("data-external") === "true") {
    const href = anchor.getAttribute("href");
    if (href) emit("external-link-click", href);
  }
}

defineExpose({ renderNow: () => renderNow(props.source) });
</script>

<template>
  <div ref="container" class="serat-preview serat-prose" data-testid="serat-preview" @click="onContainerClick" @auxclick="onContainerClick"></div>
</template>
