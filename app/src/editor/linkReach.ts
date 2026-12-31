// Which form of a link reaches its file (#436; FR-EDT-03): `resolve_links` is asked, never on a keystroke that
// only types, and the resolver keeps the answers. One call for every file's first form; a second only for the
// files whose first form names another.

import type { LinkResolver } from "@/editor/linkResolver";
import { linkKey } from "@/editor/linkState";
import { linkForms, type LinkFile } from "@/editor/linkText";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";

export type Reaches = (form: string) => boolean;

/** For each file, whether a form of a link written in `source` names it. */
export async function reachOf(resolver: LinkResolver, source: string, files: readonly LinkFile[]): Promise<Reaches[]> {
  const answers = new Map<string, LinkResolution>();
  const ask = async (targets: string[]): Promise<void> => {
    if (targets.length === 0) return;
    for (const answer of await resolver.resolve(source, targets)) answers.set(linkKey(answer.target), answer);
  };
  const reaches = files.map((file): Reaches => (form) => {
    const answer = answers.get(linkKey(form));
    if (!answer) return false;
    // Before the index is ready the tree answers, and it knows no attachment: the full path wins over every name.
    if (answer.via === "tree" && !file.note) return form === file.path;
    return answer.path === file.path;
  });
  const forms = files.map(linkForms);
  await ask(forms.flatMap((all) => all.slice(0, 1)));
  await ask(forms.flatMap((all, i) => (all.length > 1 && !reaches[i]!(all[0]!) ? all.slice(1) : [])));
  return reaches;
}
