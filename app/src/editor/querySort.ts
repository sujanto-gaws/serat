// The header sort of a query table (task #291; FR-VIW-01: by declared kind). A local reordering of the
// rows already received: no query is built or rewritten (C-03) and nothing is written (C-04).

import { parseLinkInner } from "@/editor/linkState";
import { wholeLink } from "@/editor/linkText";
import type { BlockMemory } from "@/editor/queryRunner";
import type { QueryAnswer } from "@/ipc/generated/QueryAnswer";
import type { QueryColumnKind } from "@/ipc/generated/QueryColumnKind";
import type { QueryRow } from "@/ipc/generated/QueryRow";
import type { QueryValue } from "@/ipc/generated/QueryValue";

/** What `coerce.rs` accepts as a number: an undeclared field arrives as a string. */
const NUMERIC = /^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$/;

export function numericValue(value: QueryValue): number | null {
  if (typeof value === "number") return value;
  if (typeof value !== "string" || !NUMERIC.test(value)) return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

/** A link sorts by the label shown. */
function label(value: QueryValue): string {
  if (Array.isArray(value)) return value.map(label).join(", ");
  const text = String(value);
  const inner = wholeLink(text);
  if (inner === null) return text;
  const link = parseLinkInner(inner);
  return link.display ?? link.target;
}

/** Code point order, which is SQLite's byte order for UTF-8 (`<` compares UTF-16 units). */
function compareText(a: string, b: string): number {
  const x = [...a];
  const y = [...b];
  for (let i = 0; i < x.length && i < y.length; i++) {
    const difference = x[i].codePointAt(0)! - y[i].codePointAt(0)!;
    if (difference !== 0) return difference;
  }
  return x.length - y.length;
}

type Key = number | string;

function keyOf(value: QueryValue, kind: QueryColumnKind): Key | null {
  if (value === null) return null; // missing, or did not coerce
  if (typeof value === "boolean") return kind === "bool" ? Number(value) : String(value);
  if (kind === "num" || kind === "any") {
    const n = numericValue(value);
    if (n !== null) return n;
  }
  if (kind === "date") return label(value);
  return label(value).replace(/[A-Z]/g, (c) => c.toLowerCase()); // ASCII only, as SQ sorts
}

/** Numbers before text (a column declared `any` can hold both). */
function compare(a: Key, b: Key): number {
  if (typeof a === "number") return typeof b === "number" ? a - b : -1;
  return typeof b === "number" ? 1 : compareText(a, b);
}

/** `rows` sorted by one column. Ties keep the query's order; missing values are last both ways. */
export function sortRows(rows: QueryRow[], answer: QueryAnswer, sort: NonNullable<BlockMemory["sort"]>): QueryRow[] {
  const { kind } = answer.columns[sort.column];
  const sign = sort.direction === "ascending" ? 1 : -1;
  return rows
    .map((row) => ({ row, key: keyOf(row.cells[sort.column]?.value ?? null, kind) }))
    .sort((a, b) => {
      if (a.key === null || b.key === null) return Number(a.key === null) - Number(b.key === null);
      return sign * compare(a.key, b.key);
    })
    .map(({ row }) => row);
}
