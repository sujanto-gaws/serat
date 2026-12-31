// One canvas, one render (pdf.js refuses a second). The real `loadPdf` and `PdfViewer` over a pdf.js
// whose render fails when draws overlap, so a later page must cancel the one still drawing.

import { flushPromises, mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

const painted: number[] = [];
let hold = false;
let busy = false;

vi.mock("pdfjs-dist", () => ({
  GlobalWorkerOptions: { workerPort: {} },
  PDFDataRangeTransport: class {},
  TextLayer: class {
    render = async () => undefined;
    cancel() {}
  },
  getDocument: () => ({
    destroy: async () => undefined,
    promise: Promise.resolve({
      numPages: 10,
      getPage: async (n: number) => ({
        getViewport: () => ({ width: 600, height: 800 }),
        streamTextContent: () => null,
        render: () => {
          if (busy) throw new Error("Cannot use the same canvas during multiple render() operations.");
          busy = true;
          let cancel: () => void = () => {};
          const promise = new Promise<void>((resolve, reject) => {
            const finish = () => {
              busy = false;
              painted.push(n);
              resolve();
            };
            // A real render task frees the canvas a tick after `cancel`, not at once.
            cancel = () =>
              void Promise.resolve().then(() => {
                busy = false;
                reject(Object.assign(new Error("cancelled"), { name: "RenderingCancelledException" }));
              });
            if (!hold) void Promise.resolve().then(finish);
          });
          return { promise, cancel: () => cancel() };
        },
      }),
    }),
  }),
}));

const { default: PdfViewer } = await import("./PdfViewer.vue");

describe("PdfViewer: a page chosen while another is drawing", () => {
  it("cancels the draw in progress and shows the last page chosen, with no error", async () => {
    hold = true;
    const w = mount(PdfViewer, { props: { path: "d/c.pdf", length: 10, name: "c.pdf", startPage: 4 } });
    await vi.waitFor(() => expect(busy).toBe(true));
    const viewer = w.vm as unknown as { showPage(n: number): void };
    viewer.showPage(8);
    hold = false;
    await w.get('[data-testid="pdf-next"]').trigger("click"); // and again before page 8 has begun
    await vi.waitFor(() => expect(painted).toEqual([9]));
    await flushPromises();
    expect(w.find('[data-testid="pdf-error"]').exists()).toBe(false);
    expect((w.get('[data-testid="pdf-page"]').element as HTMLInputElement).value).toBe("9");
  });
});
