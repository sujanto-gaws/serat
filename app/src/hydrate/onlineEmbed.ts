// The placeholder of an embedded file stored online only (online-only-files.md, "Embeds, transclusions and
// previews"; FR-VLT-12, US-43, NFR-USE-01), shared by the live-preview widgets and split preview. Drawing it
// downloads nothing: it only asks `asset_info`, which opens nothing that is online only (ADR-0018). The
// element updates itself from the hydration store, so progress never reaches the editor's state.

import { watch } from "vue";

import { assetUrl } from "@/editor/assetUrl";
import { assetInfo } from "@/ipc/client";
import { escapeUntrusted } from "@/refused/refusedText";
import type { useHydrationStore } from "@/stores/hydration";
import { amountText, CLOUD_PATH } from "./notLocalText";

export interface EmbedHost {
  store: ReturnType<typeof useHydrationStore>;
  /** Activating a PDF chip: the ordinary explicit open. */
  open(path: string): void;
  /** The element changed size (the editor measures again). */
  resized?(): void;
}

/**
 * One `asset_info` without `hydrate`: record the file as online only, or forget an idle record. Asked once
 * per path until the index changes (split preview redraws on every typing pause, NFR-PRF-02), and not at
 * all once the platform has shown it gives no signal. `again`: an `<img>` has just failed, so ask anew.
 */
export function probeEmbed(host: EmbedHost, path: string, again = false): Promise<void> {
  const { store } = host;
  if (store.noSignal) return Promise.resolve();
  const before = store.asked.get(path);
  if (before && !again) return before;
  const generation = store.generation;
  const asked = assetInfo({ path }).then(
    (info) => {
      if (generation !== store.generation) return;
      if (info.local === false) store.learn(path, info.bytes);
      else {
        if (info.local === undefined) store.noSignal = true;
        store.found(path);
      }
    },
    () => undefined, // missing or refused: the ordinary placeholder stands
  );
  store.asked.set(path, asked);
  return asked;
}

export interface EmbedSpec {
  /** Resolved vault path. */
  path: string;
  /** The name as written; an image's `alt`. */
  label: string;
  /** What an image's mark shows, where that is not `label`. */
  mark?: string;
  /** `pdf` is a chip that opens the viewer; the others offer Download in place. */
  kind: "image" | "pdf" | "file";
  /** What stands there while the file is local (not for `image`, which draws its `<img>`). */
  content?: () => Node;
  width?: string | null;
}

export interface MountedEmbed {
  dom: HTMLElement;
  destroy(): void;
}

function element<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text = ""): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  made.className = className;
  made.textContent = text;
  return made;
}

function cloud(): HTMLElement {
  const wrap = element("span", "serat-cloud");
  wrap.title = "Stored online only";
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  for (const [name, value] of Object.entries({ viewBox: "0 0 16 16", width: "16", height: "16", "aria-hidden": "true", focusable: "false" })) {
    svg.setAttribute(name, value);
  }
  const outline = document.createElementNS(ns, "path");
  for (const [name, value] of Object.entries({ d: CLOUD_PATH, fill: "none", stroke: "currentColor", "stroke-width": "1.3", "stroke-linejoin": "round" })) {
    outline.setAttribute(name, value);
  }
  svg.appendChild(outline);
  wrap.appendChild(svg);
  return wrap;
}

/** A mark: plain text where a picture is not drawn. */
export function embedMark(text: string): HTMLElement {
  return element("span", "serat-embed-placeholder", text);
}

export function imageNotLoaded(label: string): HTMLElement {
  return embedMark(label === "" ? "[image not loaded]" : `[image not loaded: ${label}]`);
}

export function mountEmbed(spec: EmbedSpec, host: EmbedHost): MountedEmbed {
  const dom = element("span", "serat-online-embed-host");
  const name = escapeUntrusted(spec.path.slice(spec.path.lastIndexOf("/") + 1));
  const failed = spec.mark ?? spec.label;
  let destroyed = false;
  let drawn: "content" | "chip" | "box" | "gone" | null = null;

  // Built once and then only rewritten, so a focused button keeps focus from Download to Cancel to Retry.
  const box = element("span", "serat-online-embed");
  box.dataset.testid = "online-embed";
  const state = element("span", "serat-online-embed-text");
  state.setAttribute("role", "status");
  const amount = element("span", "serat-online-embed-text serat-online-embed-amount");
  const button = element("button", "serat-online-embed-button");
  button.type = "button";
  box.append(cloud(), element("span", "serat-online-embed-name", name), state, amount, button);
  button.addEventListener("mousedown", (event) => event.preventDefault()); // the caret stays where it is
  button.addEventListener("click", (event) => {
    event.preventDefault();
    if (host.store.embeds[spec.path]?.phase === "downloading") host.store.cancelPath(spec.path);
    else host.store.downloadEmbed(spec.path);
  });
  box.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || host.store.embeds[spec.path]?.phase !== "downloading") return;
    event.preventDefault();
    event.stopPropagation();
    host.store.cancelPath(spec.path);
  });

  function image(): Node {
    let src: string;
    try {
      src = assetUrl(spec.path); // a path the builder refuses is never requested
    } catch {
      return imageNotLoaded(failed);
    }
    const img = element("img", "serat-embed-widget");
    img.src = src;
    img.alt = spec.label;
    if (spec.width && /^\d+$/.test(spec.width)) img.width = Number(spec.width);
    img.addEventListener(
      "error",
      () => {
        img.replaceWith(imageNotLoaded(failed));
        if (!destroyed) void probeEmbed(host, spec.path, true);
      },
      { once: true },
    );
    img.addEventListener("load", () => host.resized?.(), { once: true });
    return img;
  }

  function chip(): HTMLElement {
    const open = element("button", "serat-online-embed serat-online-embed-chip");
    open.type = "button";
    open.dataset.testid = "online-embed-chip";
    open.setAttribute("aria-label", `Open ${name}, online only`);
    open.append(cloud(), element("span", "serat-online-embed-name", name), element("span", "serat-online-embed-text", "Stored online only"));
    open.addEventListener("mousedown", (event) => event.preventDefault());
    open.addEventListener("click", (event) => {
      event.preventDefault();
      host.open(spec.path);
    });
    return open;
  }

  function show(kind: NonNullable<typeof drawn>, node: () => Node): void {
    if (drawn === kind) return;
    drawn = kind;
    dom.replaceChildren(node());
  }

  function draw(): void {
    const record = host.store.embeds[spec.path];
    if (!record) {
      show("content", () => (spec.kind === "image" ? image() : (spec.content?.() ?? document.createTextNode(""))));
    } else if (record.phase === "gone") {
      show("gone", () =>
        spec.kind === "image" ? imageNotLoaded(failed) : element("span", "serat-embed-placeholder", `[not loaded: ${spec.label}]`),
      );
    } else if (spec.kind === "pdf") {
      show("chip", chip);
    } else {
      const downloading = record.phase === "downloading";
      state.textContent = downloading ? "Downloading…" : record.phase === "failed" ? "Couldn't download." : "Stored online only";
      amount.textContent = downloading ? amountText(record.bytes, record.total) : "";
      const verb = downloading ? "Cancel" : record.phase === "failed" ? "Retry" : "Download";
      button.textContent = verb;
      button.setAttribute("aria-label", downloading ? `Cancel download of ${name}` : record.phase === "failed" ? `Retry download of ${name}` : `Download ${name}`);
      show("box", () => box);
    }
    host.resized?.();
  }

  const stop = watch(
    () => {
      const record = host.store.embeds[spec.path];
      return record ? `${record.phase} ${record.bytes} ${record.total}` : "";
    },
    draw,
    { flush: "sync" },
  );
  draw();
  // Redrawn from a record kept from before: the sync client may have fetched the file since.
  if (host.store.embeds[spec.path]?.phase === "online") void probeEmbed(host, spec.path);

  return {
    dom,
    destroy() {
      destroyed = true;
      stop();
    },
  };
}
