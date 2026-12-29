import { act } from "@testing-library/react";
import { EditorView } from "@codemirror/view";

/** Helpers for tests that drive the script text box (CodeMirror, whose text is not a form value). */

function viewOf(element: Element): EditorView {
  const view = EditorView.findFromDOM(element as HTMLElement);
  if (!view) throw new Error("not a script text box");
  return view;
}

/** The text of the box. */
export function scriptOf(element: Element): string {
  return viewOf(element).state.doc.toString();
}

/** The selection of the box as `[start, end]` (UTF-16 offsets). */
export function selectionOf(element: Element): [number, number] {
  const { from, to } = viewOf(element).state.selection.main;
  return [from, to];
}

/**
 * Typing: replace the whole text with `text` (as pasting would), the caret at `caret` (default: the end).
 * It reaches the box's listeners like a change by the person.
 */
export function typeScript(element: Element, text: string, caret = text.length): void {
  const view = viewOf(element);
  act(() => {
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text }, selection: { anchor: caret }, userEvent: "input.type" });
  });
}

/** Put the caret (or a selection) without changing the text, as a click would. */
export function moveCaret(element: Element, anchor: number, head = anchor): void {
  const view = viewOf(element);
  act(() => { view.dispatch({ selection: { anchor, head }, userEvent: "select.pointer" }); });
}

/** Press a key on the box: the handlers of the box see it as the browser's keydown. */
export function pressKey(element: Element, key: string): boolean {
  const view = viewOf(element);
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  act(() => { view.contentDOM.dispatchEvent(event); });
  return !event.defaultPrevented;
}
