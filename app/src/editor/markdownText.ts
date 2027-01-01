// Text as the Markdown reader hands it on (FR-EDT-02, NFR-SEC-01).

const NAMED: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"' };

/** A written destination: without backslash escapes, and its numeric references and `&amp;`, `&lt;`, `&gt;`,
 * `&quot;` read. In one pass, so that what an escape covers is not read again. Other named entities stay. */
export const destination = (text: string): string =>
  text.replace(
    /\\([!-/:-@[-`{-~])|&(?:(amp|lt|gt|quot)|#(\d{1,7})|#[xX]([0-9a-fA-F]{1,6}));/g,
    (_all, escaped?: string, named?: string, decimal?: string, hex?: string) => {
      if (escaped !== undefined) return escaped;
      if (named !== undefined) return NAMED[named]!;
      const code = decimal !== undefined ? Number(decimal) : parseInt(hex!, 16);
      const valid = code > 0 && code <= 0x10ffff && (code < 0xd800 || code > 0xdfff);
      return String.fromCodePoint(valid ? code : 0xfffd);
    },
  );
