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

  constructor(
    private readonly ask: (() => Promise<IndexRead<TypeRegistry>>) | undefined,
    private readonly changed: () => void,
  ) {}

  async refresh(): Promise<void> {
    if (!this.ask) return;
    if (this.asking) {
      this.again = true;
      return;
    }
    this.asking = true;
    do {
      this.again = false;
      let next: FieldHost["types"] = "unready";
      let seen = "unready";
      try {
        const read = await this.ask();
        if (read?.kind === "ready") {
          // A type left out of a truncated answer is treated as undeclared.
          next = new Map(read.value.types.map((type) => [type.name, type.fields]));
          seen = JSON.stringify(read.value.types);
        }
      } catch {
        /* no declarations: nothing is judged */
      }
      if (seen !== this.seen) {
        this.seen = seen;
        this.types = next;
        this.changed();
      }
    } while (this.again);
    this.asking = false;
  }
}
