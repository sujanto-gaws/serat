// The type declarations the editor marks and completes by (#366; FR-STR-02, NFR-PRF-02; inline-fields.md, "IPC data
// needed"). Asked at vault open, when the index becomes ready and on every `index://changed`, one request in flight,
// and never from the typing path.

import { Facet, StateEffect } from "@codemirror/state";

import type { IndexRead } from "@/ipc/generated/IndexRead";
import type { TypeRegistry } from "@/ipc/generated/TypeRegistry";
import type { TypeField } from "@/ipc/generated/TypeField";

export interface FieldHost {
  /** Each declared type's fields in order; `loading` before the first answer, `unready` where there is none. */
  types: ReadonlyMap<string, readonly TypeField[]> | "loading" | "unready";
}

export const fieldHost = Facet.define<FieldHost, FieldHost>({ combine: (values) => values[0] ?? { types: "unready" } });

/** The declarations changed: marks are decided again. */
export const typesChanged = StateEffect.define<null>();

export class TypeDeclarations implements FieldHost {
  types: FieldHost["types"] = "loading";
  private asking = false;
  private again = false;
  private seen = "";
  /** Rises when the declarations become another vault's: what was asked before is dropped. */
  private generation = 0;

  constructor(
    private readonly ask: (() => Promise<IndexRead<TypeRegistry>>) | undefined,
    private readonly changed: () => void,
  ) {}

  /** Another vault: loading until it has answered, and nothing of the old one's is kept or taken. */
  reset(): void {
    this.generation += 1;
    this.asking = false;
    this.types = "loading";
    this.seen = "loading";
    try {
      this.changed();
    } finally {
      void this.refresh();
    }
  }

  async refresh(): Promise<void> {
    if (!this.ask) return;
    if (this.asking) {
      this.again = true;
      return;
    }
    this.asking = true;
    const generation = this.generation;
    try {
      await this.read(generation);
    } finally {
      // A `reset` has handed the state to a newer call.
      if (generation === this.generation) this.asking = false;
    }
  }

  private async read(generation: number): Promise<void> {
    do {
      this.again = false;
      let next: FieldHost["types"] = "unready";
      let seen = "unready";
      try {
        const read = await this.ask!();
        if (read?.kind === "ready") {
          // A type left out of a truncated answer is treated as undeclared.
          next = new Map(read.value.types.map((type) => [type.name, type.fields]));
          seen = JSON.stringify(read.value.types);
        }
      } catch {
        /* no declarations: nothing is judged */
      }
      if (generation !== this.generation) return;
      if (seen !== this.seen) {
        this.seen = seen;
        this.types = next;
        this.changed();
      }
    } while (this.again);
  }
}
