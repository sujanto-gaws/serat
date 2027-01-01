// Shared link state (FR-EDT-03, architecture.md §9.3 "Links and embeds"):
// the editor-state half of link resolution. The async half (batching,
// caching, IPC) is `linkResolver.ts`; this module is deliberately free of
// both IPC and decorations so `blockWidgets.ts` (embed images) and `links.ts`
// (link styling, completion) can share it without importing each other.

import { StateEffect, StateField } from "@codemirror/state";

import { readLink, type ParsedLink } from "@/editor/linkText";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";

/** Cache/lookup key for a link target. Resolution is case-insensitive for
 * ASCII only (§9.3: "NOCASE folds ASCII only"), so only A-Z are folded:
 * `[[Foo]]` and `[[foo]]` share an entry, `[[É]]` and `[[é]]` do not. */
export function linkKey(target: string): string {
  return target.trim().replace(/[A-Z]/g, (c) => c.toLowerCase());
}

/** How a link's inside is read lives in `linkText.ts`, shared with the preview. */
export { readLink as parseLinkInner, type ParsedLink };

/** The inner text of a `[[..]]` / `![[..]]` node's source, or null. */
export function innerOfLinkNode(nodeText: string): string | null {
  const match = /^!?\[\[([\s\S]*)\]\]$/.exec(nodeText);
  return match ? match[1] : null;
}

/** Results arriving from `resolve_links`; merged into the state field. */
export const setResolutions = StateEffect.define<LinkResolution[]>();

/** The same for the addresses of pictures (#459), each answer's `target` the address as it was sent. */
export const setAddresses = StateEffect.define<LinkResolution[]>();

/** Asks the links plugin to rebuild its decorations (cache invalidated, viewport rescan). */
export const refreshLinks = StateEffect.define<null>();

export const resolutionsField = StateField.define<ReadonlyMap<string, LinkResolution>>({
  create: () => new Map(),
  update(value, tr) {
    let next: Map<string, LinkResolution> | null = null;
    for (const effect of tr.effects) {
      if (effect.is(setResolutions)) {
        next ??= new Map(value);
        for (const resolution of effect.value) next.set(linkKey(resolution.target), resolution);
      }
    }
    return next ?? value;
  },
});

/** What the addresses of `![alt](address)` name, by the address as it is: not trimmed, not folded, and apart from
 * the wikilinks' keys, since `[[b.png]]` and `(b.png)` can differ. */
export const addressesField = StateField.define<ReadonlyMap<string, LinkResolution>>({
  create: () => new Map(),
  update(value, tr) {
    let next: Map<string, LinkResolution> | null = null;
    for (const effect of tr.effects) {
      if (effect.is(setAddresses)) {
        next ??= new Map(value);
        for (const resolution of effect.value) next.set(resolution.target, resolution);
      }
    }
    return next ?? value;
  },
});

/**
 * The path a lookup gives an embedded file or a picture: null says that the index has none, so its mark stands;
 * undefined that this is not known yet, so its text stays. An answer is final when it names a file or the index
 * gave it: before the index is ready (`via: "tree"`) the answer knows notes only (editor.md, "Before the answer").
 */
export const picturePath = (answer: LinkResolution | undefined): string | null | undefined =>
  answer?.path ?? (answer && answer.via !== "tree" ? null : undefined);

/** Whether any transaction in `tr` carried a resolution update. */
export function hasResolutionEffect(effects: readonly StateEffect<unknown>[]): boolean {
  return effects.some((e) => e.is(setResolutions) || e.is(setAddresses));
}
