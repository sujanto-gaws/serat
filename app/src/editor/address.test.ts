// What is handed to the system, and what is refused (#440; FR-EDT-02, NFR-SEC-01; T-09).

import { describe, expect, it } from "vitest";

import { addressTooltip, readAddress, shownAddress } from "@/editor/address";

describe("readAddress", () => {
  it.each([
    ["https://example.com", "https://example.com/"],
    ["HTTP://Example.com/A b", "http://example.com/A%20b"],
    ["<https://example.com/x>", "https://example.com/x"],
    ["www.example.com/a", "http://www.example.com/a"],
    ["mailto:a@example.com", "mailto:a@example.com"],
    ["a@example.com", "mailto:a@example.com"],
    ["https://b\u00FCcher.example/\u00E9", "https://xn--bcher-kva.example/%C3%A9"],
    ["https://\u0430pple.com", "https://xn--pple-43d.com/"],
  ])("%s is handed over as %s", (written, href) => {
    expect(readAddress(written)).toEqual({ kind: "web", href });
  });

  it.each(["javascript:alert(1)", "JavaScript:alert(1)", "data:text/html,x", "file:///etc/passwd", "obsidian://open", "tel:123", "vbscript:x", "C:\\x.exe"])(
    "%s is another scheme",
    (written) => expect(readAddress(written)).toEqual({ kind: "scheme" }),
  );

  it.each(["https://a\n.example", "https://a.example/\u0000", "\u0001https://a.example", "java\tscript:x", "https:a.example", "http://[", "https://"])(
    "%j opens nothing",
    (written) => expect(readAddress(written)).toEqual({ kind: "bad" }),
  );

  it.each(["note.md", "folder/Note%20x.md", "#heading", "../up.md", "//host/share"])("%s is a path", (written) => {
    expect(readAddress(written)).toEqual({ kind: "path" });
  });

  it("a long address is cut in the middle, keeping the scheme and the host", () => {
    const long = `https://host.example/${"a".repeat(300)}end`;
    expect(shownAddress(long).startsWith("https://host.example/")).toBe(true);
    expect(shownAddress(long).endsWith("end")).toBe(true);
    expect(shownAddress(long).length).toBeLessThan(110);
    const host = `https://${"h".repeat(120)}.example/path`;
    expect(shownAddress(host)).toContain(".example/");
  });

  it("the tooltip names the application", () => {
    expect(addressTooltip("https://a.example/")).toBe("Opens in your browser: https://a.example/");
    expect(addressTooltip("mailto:a@b.example")).toBe("Opens in your mail app: mailto:a@b.example");
  });
});
