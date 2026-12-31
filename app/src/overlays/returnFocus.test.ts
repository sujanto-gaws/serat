/** #421 (NFR-USE-01; components.md, "Where focus returns from a strip panel"): what a browser spec cannot
 * reach: an origin that is gone, or none. */
import { describe, expect, it } from "vitest";
import { returnFromPanel } from "@/overlays/returnFocus";

describe("returnFromPanel", () => {
  const make = (html: string): HTMLElement => {
    document.body.innerHTML = html;
    return document.body.firstElementChild as HTMLElement;
  };
  const run = (origin: HTMLElement | null) => {
    let asked = 0;
    return { returned: returnFromPanel(origin, () => void (asked += 1)), asked };
  };

  it("asks the host for the editor's shadow host", () => {
    const host = make("<div></div>");
    host.attachShadow({ mode: "open" });
    expect(run(host)).toEqual({ returned: true, asked: 1 });
  });

  it("leaves it to the panel when nothing had focus or the origin is gone", () => {
    const gone = make("<button></button>");
    gone.remove();
    for (const origin of [null, document.body, gone]) expect(run(origin)).toEqual({ returned: false, asked: 0 });
  });
});
