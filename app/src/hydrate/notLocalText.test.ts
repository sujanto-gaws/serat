// Sizes in the online-only copy (FR-VLT-12, US-43, task #305).

import { describe, expect, it } from "vitest";

import { formatBytes } from "./notLocalText";

describe("formatBytes", () => {
  it.each([
    [1_048_000, "1023.4 KiB"],
    [1_048_524, "1023.9 KiB"],
    [1_048_525, "1.0 MiB"],
    [1_048_575, "1.0 MiB"],
    [1_048_576, "1.0 MiB"],
  ])("%i bytes reads %s", (bytes, text) => {
    expect(formatBytes(bytes)).toBe(text);
  });
});
