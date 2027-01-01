// What is handed to the system, and what is refused (#440; FR-EDT-02, NFR-SEC-01; T-09).

import { describe, expect, it } from "vitest";

import { addressTooltip, focusedLine, readAddress, shownAddress } from "@/editor/address";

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
    expect(addressTooltip("mailto:a@b.example")).toBe("Opens in your mail app\nTo: a@b.example");
  });
});

describe("what a mail link may carry, and its hint (#440; NFR-SEC-01; architecture.md \u00A79.3, editor.md)", () => {
  const href = (written: string) => {
    const address = readAddress(written);
    return address.kind === "web" ? address.href : address.kind;
  };

  it.each(["attach", "attachment", "Attach", "%61ttach", "in-reply-to"])("%s is dropped and the link still opens", (name) => {
    expect(href(`mailto:a@b.example?${name}=/home/me/secret`)).toBe("mailto:a@b.example");
    expect(href(`mailto:a@b.example?subject=s&${name}=/x&body=t`)).toBe("mailto:a@b.example?subject=s&body=t");
  });

  it("recipients are counted after decoding, each `,` or `;` beginning another", () => {
    expect(addressTooltip(href("mailto:?to=a%40x.c%2Cb%40y.c"))).toBe("Opens in your mail app, to 2 recipients\nTo: a@x.c, b@y.c");
    expect(focusedLine(href("mailto:a@x.c%3Bb@y.c?cc=c@z.c;d@z.c"))).toBe("opens your mail app, to 4 recipients");
  });

  it("the hint names every recipient, then the subject and the message cut after 60 characters", () => {
    const out = href(
      `mailto:ann@example.com?attach=/x&subject=Minutes&subject=${"s".repeat(61)}&body=Hello%0D%0A%09all&cc=cy@example.com&bcc=z@other.example&to=ben@example.com&attach=/y`,
    );
    expect(out).not.toContain("attach");
    expect(addressTooltip(out)).toBe(
      [
        "Opens in your mail app, to 4 recipients",
        "To: ann@example.com, ben@example.com",
        "Cc: cy@example.com",
        "Bcc: z@other.example",
        "Subject: Minutes",
        `Subject: ${"s".repeat(60)}\u2026`,
        "Message: Hello  all",
      ].join("\n"),
    );
    expect(focusedLine(out)).toBe("opens your mail app, to 4 recipients");
  });

  it("50 recipients are never cut", () => {
    const many = Array.from({ length: 50 }, (_, i) => `r${i}@b.example`);
    const out = href(`mailto:${many.join(",")}?body=x`);
    expect(addressTooltip(out)).toContain(`To: ${many.join(", ")}\nMessage: x`);
    expect(addressTooltip(out)).toContain("to 50 recipients");
  });

  it("with nobody in To it says so, and shows what is sent escaped", () => {
    expect(addressTooltip(href("mailto:?subject=%E2%80%AEgpj"))).toBe("Opens in your mail app\nTo: none set\nSubject: \u27E8U+202E\u27E9gpj");
    expect(focusedLine("mailto:a@b.example")).toBe("opens your mail app");
  });

  it.each([
    ["mailto:a@b.example?subject=x&amp;attach=/f", "mailto:a@b.example?subject=x"],
    ["mailto:a@b.example?subject=x;attach=/f", "mailto:a@b.example?subject=x%3Battach%3D%2Ff"],
    ["mailto:a@b.example?subject=x%26attach=/f", "mailto:a@b.example?subject=x%26attach%3D%2Ff"],
    ["mailto:a@b.example&attach=/f", "mailto:a@b.example%26attach%3D%2Ff"],
    ["mailto:a@b.example#&attach=/f", "mailto:a@b.example"],
    ["mailto:a@b.example?subject=a'(b)*!", "mailto:a@b.example?subject=a%27%28b%29%2A%21"],
    ["mailto:me+list@b.example?TO=you+x@c.example", "mailto:me+list@b.example?to=you+x@c.example"],
    ["mailto:a@b.example?%zz=1&subject=%zz&body=ok", "mailto:a@b.example?body=ok"],
    ["mailto:a@b.example?body=one%0D%0Atwo%09three", "mailto:a@b.example?body=one%0D%0Atwo%09three"],
  ])("%s is built anew as %s", (written, out) => expect(href(written)).toBe(out));

  it.each([
    "mailto:a@b.example%0Aattach:x",
    "mailto:a@b.example?to=c%0D@d.example",
    "mailto:a@b.example?subject=x%0Aattach:%20/f",
    "mailto:a@b.example?x-other=%00",
    "mailto:a@b.example?body=%1B",
  ])("%s opens nothing", (written) => expect(href(written)).toBe("bad"));
});

describe("who a mail link writes to cannot be taken for another (#440; NFR-SEC-01)", () => {
  const to = (written: string) => {
    const address = readAddress(written);
    if (address.kind !== "web") throw new Error(address.kind);
    return { href: address.href, shown: addressTooltip(address.href).split("\n")[1] };
  };

  it("a domain that is not ASCII stands beside its xn-- form, and what is handed over is unchanged", () => {
    const { href, shown } = to("mailto:billing@p\u0430ypal.com?cc=a@b\u00FCcher.example");
    expect(href).toBe("mailto:billing@p%D0%B0ypal.com?cc=a@b%C3%BCcher.example");
    expect(shown).toBe("To: billing@p\u0430ypal.com (xn--pypal-4ve.com)");
    expect(addressTooltip(href)).toContain("Cc: a@b\u00FCcher.example (xn--bcher-kva.example)");
  });

  it.each([
    ["a@pay\u200Bpal.com", "To: a@pay%E2%80%8Bpal.com"],
    ["a@\uFF50aypal.com", "To: a@%EF%BD%90aypal.com"],
    ["a@\u0430%2Fb.com", "To: a@%D0%B0/b.com"],
    ["a@\u{1D429}aypal.com", "To: a@%F0%9D%90%A9aypal.com"],
    ["a@\u{1F600}%2Fx.com", "To: a@%F0%9F%98%80/x.com"],
  ])("a domain with no xn-- form to show keeps its odd characters encoded: %s", (written, shown) => {
    expect(to(`mailto:${written}`).shown).toBe(shown);
  });

  it("runs of blanks, no-break spaces included, are one space", () => {
    const { href, shown } = to(`mailto:?to=friend@a.example${"%C2%A0%20".repeat(40)}%E3%80%80<x@evil.example>`);
    expect(shown).toBe("To: friend@a.example <x@evil.example>");
    expect(href).toContain("%C2%A0%20%C2%A0");
  });
});

describe("a bare email address (#448)", () => {
  it.each(["a@b.c", "a@b..", "a@..."])("%s has a dot inside its domain", (written) => {
    expect(readAddress(written)).toMatchObject({ kind: "web" });
  });

  it.each(["a@b", "a@.b", "a@b.", "a@", "@b.c", "a@b@c.d"])("%s is not one", (written) => {
    expect(readAddress(written)).toEqual({ kind: "path" });
  });

  it("a very long domain that is none is read at once", () => {
    const before = performance.now();
    expect(readAddress(`a@${".".repeat(100_000)}/`)).toEqual({ kind: "path" });
    expect(performance.now() - before).toBeLessThan(1000);
  });
});
