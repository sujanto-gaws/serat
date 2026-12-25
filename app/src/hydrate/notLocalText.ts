// Copy and formatting for online-only files (index-state-copy.md, "Online-only files"; FR-VLT-12, US-43).

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  // The unit is chosen after rounding, so no size reads "1024.0 KiB".
  const kib = (n / 1024).toFixed(1);
  if (Number(kib) < 1024) return `${kib} KiB`;
  return `${(n / 1024 / 1024).toFixed(1)} MiB`;
}

/** The strip button's text. `null` = render nothing (absent or zero). */
export function notLocalCountText(count: number | null): string | null {
  if (count === null || count <= 0) return null;
  return count === 1 ? "1 file online only" : `${count} files online only`;
}

/** The amount line: size before bytes (online-only-files.md, "The progress line"). Empty: none. */
export function amountText(bytes: number, total: number | null): string {
  if (bytes <= 0) return total ? `${formatBytes(total)} to download` : "";
  return total ? `${formatBytes(bytes)} of ${formatBytes(total)}` : `${formatBytes(bytes)} downloaded`;
}

/** The mark's outline on a 16-unit box, drawn by `CloudGlyph.vue` and the embed placeholder. */
export const CLOUD_PATH = "M4.5 12.5h7a3 3 0 0 0 .4-5.97A4 4 0 0 0 4.2 7.02 2.75 2.75 0 0 0 4.5 12.5Z";
