// What a drawn query result learns from `resolve_links` (task #291): which links are unresolved, and
// which image covers a gallery card. After the draw, never inside it; drawing downloads nothing (an image
// that is not local is a 404 from the asset scheme, ADR-0018 item 9).

import { assetUrl, isImageTarget } from "@/editor/assetUrl";
import { linkKey } from "@/editor/linkState";
import type { QueryActions } from "@/editor/queryRender";

/** The most targets one `resolve_links` call answers. */
export const RESOLVE_BATCH = 1000;

/** The title span of each cover, kept while an image stands in its place. */
const titles = new WeakMap<HTMLElement, Element>();

/** Shows the image at `path`, or with null (or a path the builder refuses) the title. */
function showCover(cover: HTMLElement, path: string | null): void {
  if (cover.dataset.cover === (path ?? undefined)) return;
  const title = titles.get(cover) ?? cover.firstElementChild!;
  titles.set(cover, title);
  let src: string | null = null;
  try {
    if (path !== null) src = assetUrl(path);
  } catch {
    // a path the builder refuses is never requested
  }
  if (path === null || src === null) {
    delete cover.dataset.cover;
    cover.replaceChildren(title);
    return;
  }
  cover.dataset.cover = path;
  const img = document.createElement("img");
  img.loading = "lazy";
  img.alt = ""; // the title follows
  img.src = src;
  img.addEventListener("error", () => img.replaceWith(title), { once: true });
  cover.replaceChildren(img);
}

export function decorateLinks(body: HTMLElement, fromPath: string | null, actions: QueryActions, changed: () => void): void {
  const anchors = [...body.querySelectorAll<HTMLAnchorElement>("a[data-target]")];
  const covers = [...body.querySelectorAll<HTMLElement>(".serat-query-cover")];
  const candidates = covers.map((cover) => JSON.parse(cover.dataset.candidates ?? "[]") as string[]);
  const wanted = new Map<string, string>(); // key -> first spelling
  for (const target of [...anchors.map((a) => a.dataset.target!), ...candidates.flat()]) {
    if (!wanted.has(linkKey(target))) wanted.set(linkKey(target), target);
  }
  const apply = (found: Map<string, string | null>): void => {
    for (const a of anchors) {
      const target = a.dataset.target!;
      if (!found.has(linkKey(target))) continue; // not answered: no styling, never a guess
      const missing = found.get(linkKey(target)) === null;
      a.classList.toggle("serat-query-unresolved", missing);
      if (missing) a.title = `No note or file named \u201C${target}\u201D`;
      else a.removeAttribute("title");
    }
    covers.forEach((cover, i) => {
      const source = cover.dataset.source ?? "";
      const image = candidates[i].map((target) => found.get(linkKey(target))).find((path) => path != null && isImageTarget(path));
      const path = image ?? (isImageTarget(source) ? source : null); // null: the title
      showCover(cover, path);
    });
    changed();
  };
  if (wanted.size === 0 || fromPath === null || !actions.resolveLinks) {
    apply(new Map());
    return;
  }
  const targets = [...wanted.values()];
  const batches: string[][] = [];
  for (let i = 0; i < targets.length; i += RESOLVE_BATCH) batches.push(targets.slice(i, i + RESOLVE_BATCH));
  void Promise.all(batches.map((batch) => actions.resolveLinks!(fromPath, batch)))
    .then((answers) => apply(new Map(answers.flat().map((answer) => [linkKey(answer.target), answer.path]))))
    .catch(() => {
      /* asked again at the next draw */
    });
}
