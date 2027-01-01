// #460 (NFR-REL-01, FR-EDT-01): typed letters were saved in the wrong order. A scroll event can reach CodeMirror
// after a key has put its letter into the DOM and before the MutationObserver has told of it. Until
// @codemirror/view 6.43.15 the scroll handler then read the new text with the old caret, and put the caret back
// before the letter.
//
// That order of events cannot be made from outside without luck: a test in a browser fails some runs in ten.
// So this one calls the scroll handler itself, between the DOM change and the observer. It is on the private
// `DOMObserver`, and the checks below fail by name if an update renames or changes what is reached for, rather
// than let the test pass without testing.

import { EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it } from "vitest";

Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList;

interface DOMObserver {
  intersecting: boolean;
  onScroll(event: Event): void;
}

const settled = () => new Promise((done) => setTimeout(done, 20));

let view: EditorView | null = null;
afterEach(() => {
  view?.destroy();
  view = null;
  document.body.innerHTML = "";
});

describe("a scroll event between a typed letter and CodeMirror hearing of it", () => {
  it("leaves the caret after the letter, so the next one follows it", async () => {
    view = new EditorView({ doc: "first\n", parent: document.body });
    const observer = (view as unknown as { observer?: Partial<DOMObserver> }).observer;
    expect(typeof observer?.onScroll, "EditorView.observer.onScroll is gone: write this test anew").toBe("function");
    expect(typeof observer?.intersecting, "EditorView.observer.intersecting is gone: write this test anew").toBe("boolean");
    observer!.intersecting = true; // jsdom has no IntersectionObserver, and an editor off screen reads nothing

    view.focus();
    const line = () => view!.contentDOM.querySelector(".cm-line")!.firstChild as Text;
    document.getSelection()!.collapse(line(), 0);
    await settled();

    let typed = "";
    for (const letter of "ZQ") {
      // As the browser does for a key: the letter into the text node, its own caret after it.
      const at = document.getSelection()!.anchorOffset;
      line().insertData(at, letter);
      document.getSelection()!.collapse(line(), at + 1);
      observer!.onScroll!(new Event("scroll"));
      typed += letter;
      expect(view.state.doc.length, "the scroll handler no longer reads the change: this test tests nothing").toBe(
        "first\n".length + typed.length,
      );
      await settled();
    }

    expect(view.state.doc.toString()).toBe("ZQfirst\n");
    expect(view.state.selection.main.head).toBe(2);
  });
});
