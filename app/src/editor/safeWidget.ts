// The one door through which every widget of the editor draws (#398; NFR-REL-01, FR-EDT-02). CodeMirror also
// draws widgets in its own measure step, after a scroll, where no transaction and no `try` of ours is around:
// a throw there leaves the view half built, and typed text then goes to another place in the note. So no widget
// may throw: one that cannot be drawn shows the source it stands for.

import { type EditorView, WidgetType } from "@codemirror/view";

const UNDRAWN = "serat-undrawn";

export abstract class SafeWidget extends WidgetType {
  /** The source the widget stands for, shown if it cannot be drawn. */
  protected abstract get asText(): string;
  protected abstract draw(view?: EditorView): HTMLElement;
  /** As `updateDOM`: `false` to have `dom` replaced. */
  protected redraw(_dom: HTMLElement, _view?: EditorView): boolean {
    return false;
  }
  /** As `destroy`. */
  protected release(_dom: HTMLElement): void {}

  override toDOM(view?: EditorView): HTMLElement {
    try {
      return this.draw(view);
    } catch (error) {
      console.warn("A block could not be drawn; its source is shown.", error);
      const source = document.createElement("span");
      source.className = UNDRAWN;
      source.style.whiteSpace = "pre-wrap";
      source.style.display = this.asText.includes("\n") ? "block" : "inline";
      source.textContent = this.asText;
      return source;
    }
  }

  override updateDOM(dom: HTMLElement, view?: EditorView): boolean {
    if (dom.classList.contains(UNDRAWN)) return false;
    try {
      return this.redraw(dom, view);
    } catch (error) {
      console.warn("A block could not be drawn again.", error);
      return false; // drawn anew, through `toDOM`
    }
  }

  override destroy(dom: HTMLElement): void {
    try {
      this.release(dom);
    } catch (error) {
      console.warn("A block could not be taken down.", error);
    }
  }
}
