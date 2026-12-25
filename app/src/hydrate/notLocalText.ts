// Copy and formatting for online-only files (index-state-copy.md, "Online-only files"; FR-VLT-12, US-43).

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / 1024 / 1024).toFixed(1)} MiB`;
}

/** The strip button's text. `null` = render nothing (absent or zero). */
export function notLocalCountText(count: number | null): string | null {
  if (count === null || count <= 0) return null;
  return count === 1 ? "1 file online only" : `${count} files online only`;
}
