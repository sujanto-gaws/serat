// Batched, cached link resolution (architecture.md §9.3: "one batched command
// per viewport change. Results are cached for the session and invalidated by
// `index.changed`"). Nothing here runs on the keystroke path: callers (the
// links plugin) schedule `resolve` after the user pauses, and a target already
// answered costs no IPC at all.

import { linkKey } from "@/editor/linkState";
import type { LinkIpcAdapter } from "@/ipc/linkAdapter";
import type { LinkResolution } from "@/ipc/generated/LinkResolution";
import type { ResolveLinksArgs } from "@/ipc/generated/ResolveLinksArgs";

/** The most targets and addresses, together, that one `resolve_links` call answers. */
const MAX_PER_CALL = 1000;

/** What one call of `resolveBoth` has, and lacks, of one of its two lists. */
class Asking {
  readonly found: LinkResolution[] = [];
  readonly pending: Array<Promise<LinkResolution | undefined>> = [];
  readonly missing: Array<[string, string]> = [];

  constructor(
    readonly cache: Map<string, LinkResolution>,
    private readonly source: string,
    /** Keeps the two lists apart among the calls under way. */
    private readonly mark: string,
  ) {}

  slot(key: string): string {
    return `${this.source}\0${key}`;
  }

  /** The key among the calls under way. */
  flight(key: string): string {
    return this.mark + this.slot(key);
  }

  want(inflight: Map<string, Promise<LinkResolution | undefined>>, key: string, spelling: string): void {
    const hit = this.cache.get(this.slot(key));
    if (hit) return void this.found.push(hit);
    const running = inflight.get(this.flight(key));
    if (running) this.pending.push(running);
    else this.missing.push([key, spelling]);
  }

  async answers(): Promise<LinkResolution[]> {
    const all = [...this.found];
    for (const answer of await Promise.all(this.pending)) if (answer) all.push(answer);
    return all;
  }
}

export class LinkResolver {
  private cache = new Map<string, LinkResolution>();
  /** The answers for addresses, whose keys are apart from the targets'. */
  private pictures = new Map<string, LinkResolution>();
  private inflight = new Map<string, Promise<LinkResolution | undefined>>();
  private generation = 0;

  constructor(private readonly ipc: LinkIpcAdapter) {}

  private cacheKey(source: string, target: string): string {
    return `${source}\0${linkKey(target)}`;
  }

  /** Cached answer, if any — synchronous, for the render path. */
  peek(source: string, target: string): LinkResolution | undefined {
    return this.cache.get(this.cacheKey(source, target));
  }

  /** True when every target already has an answer (no IPC would be made). */
  hasAll(source: string, targets: readonly string[]): boolean {
    return targets.every((t) => this.cache.has(this.cacheKey(source, t)));
  }

  /**
   * Asks the index now, past the cache, and keeps nothing: for a link that is about to be written (#436), where
   * an old answer would put a wrong link into the file. A failed call answers nothing.
   */
  async ask(source: string, targets: string[]): Promise<LinkResolution[]> {
    try {
      return await this.ipc.resolveLinks({ source_path: source, targets });
    } catch {
      return [];
    }
  }

  /**
   * Resolves `targets` written in `source`: cached ones immediately, the rest
   * in ONE `resolve_links` call. An IPC failure leaves those targets
   * unanswered (they are asked again at the next scan) — it never throws, so
   * a transport hiccup cannot disturb typing.
   */
  async resolve(source: string, targets: readonly string[]): Promise<LinkResolution[]> {
    return (await this.resolveBoth(source, targets, [])).links;
  }

  /**
   * As `resolve`, with the addresses of pictures written `![alt](address)` (#459) in the same call. An address is
   * its own key, as it is, and its answer is told by its place after the targets'.
   */
  async resolveBoth(
    source: string,
    targets: readonly string[],
    addresses: readonly string[],
  ): Promise<{ links: LinkResolution[]; pictures: LinkResolution[] }> {
    const wanted = new Map<string, string>(); // key -> first spelling
    for (const target of targets) {
      const key = linkKey(target);
      if (!wanted.has(key)) wanted.set(key, target);
    }
    const links = new Asking(this.cache, source, "t");
    const pictures = new Asking(this.pictures, source, "a");
    for (const [key, spelling] of wanted) links.want(this.inflight, key, spelling);
    for (const address of new Set(addresses)) pictures.want(this.inflight, address, address);

    // One call for both, the targets first; more than one only past the command's limit.
    for (let at = 0; at < links.missing.length + pictures.missing.length; at += MAX_PER_CALL) {
      const named = links.missing.slice(at, at + MAX_PER_CALL);
      const from = Math.max(0, at - links.missing.length);
      const written = pictures.missing.slice(from, from + MAX_PER_CALL - named.length);
      const generation = this.generation;
      const args: ResolveLinksArgs = {
        source_path: source,
        targets: named.map(([, spelling]) => spelling),
        ...(written.length > 0 ? { addresses: written.map(([, address]) => address) } : {}),
      };
      const request = this.ipc.resolveLinks(args).then(
        (answers) => answers,
        () => [] as LinkResolution[],
      );
      const byKey = request.then(
        (answers) =>
          new Map((written.length > 0 ? answers.slice(0, named.length) : answers).map((a) => [linkKey(a.target), a] as const)),
      );
      const byAddress = request.then((answers) => {
        const map = new Map<string, LinkResolution>();
        written.forEach(([, address], i) => {
          const answer = answers[named.length + i];
          if (answer) map.set(address, { ...answer, target: address });
        });
        return map;
      });
      const keep = (asking: Asking, part: Array<[string, string]>, answered: Promise<Map<string, LinkResolution>>): void => {
        for (const [key] of part) {
          const slot = asking.slot(key);
          const one = answered.then((answers) => {
            const answer = answers.get(key);
            // An answer from before an invalidation is returned but not cached.
            if (answer && generation === this.generation) asking.cache.set(slot, answer);
            if (generation === this.generation) this.inflight.delete(asking.flight(key));
            return answer;
          });
          this.inflight.set(asking.flight(key), one);
          asking.pending.push(one);
        }
      };
      keep(links, named, byKey);
      keep(pictures, written, byAddress);
    }

    return { links: await links.answers(), pictures: await pictures.answers() };
  }

  /** Moves at each `invalidate`: whoever kept it when asking knows that an answer has been overtaken. */
  get asOf(): number {
    return this.generation;
  }

  /** `index://changed`, another vault, or the index turned ready: drop every answer; in-flight ones become uncacheable. */
  invalidate(): void {
    this.cache.clear();
    this.pictures.clear();
    this.inflight.clear();
    this.generation += 1;
  }
}
