// What the forms of a link lead to (#436; FR-EDT-03): `resolve_links` is asked each time, never the cache that
// colours links, since a stale answer would here put a wrong link into the file. One call for every file's first
// form; a second only for the files whose first form is not confirmed.

import type { LinkResolver } from "@/editor/linkResolver";
import { linkKey } from "@/editor/linkState";
import { linkForms, type LinkFile, type Reach } from "@/editor/linkText";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";

export type Reaches = (form: string) => Reach;

/** The index's own case fold (serat-core `fold_case`). */
const fold = (text: string): string =>
  Array.from(text, (c) => c.toLowerCase())
    .join("")
    .replaceAll("\u03C2", "\u03C3");

/** For each file, what a form of a link written in `source` leads to. */
export async function reachOf(resolver: LinkResolver, source: string, files: readonly LinkFile[]): Promise<Reaches[]> {
  const answers = new Map<string, LinkResolution>();
  const ask = async (targets: string[]): Promise<void> => {
    if (targets.length === 0) return;
    for (const answer of await resolver.ask(source, targets)) answers.set(linkKey(answer.target), answer);
  };
  const reaches = files.map((file): Reaches => (form) => {
    const answer = answers.get(linkKey(form));
    if (!answer) return false;
    // Before the index is ready the tree answers: it knows no attachments and may not have listed every note
    // yet, so only the whole path is certain, and for a note only if the tree names that very file.
    if (answer.via === "tree") return form === file.path && (!file.note || answer.path === file.path);
    if (answer.path === file.path) return true;
    return answer.path === null ? false : { other: answer.path, twin: fold(answer.path) === fold(file.path) };
  });
  const forms = files.map(linkForms);
  await ask(forms.flatMap((all) => all.slice(0, 1)));
  await ask(forms.flatMap((all, i) => (all.length > 1 && reaches[i]!(all[0]!) !== true ? all.slice(1) : [])));
  return reaches;
}
