import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useState } from "react";
import { CodeEditor, caretMargins, keepCaretInView } from "./CodeEditor";
import type { EditorView } from "@codemirror/view";
import { scriptOf, selectionOf, typeScript } from "./scriptEditorTest";

function Host({ onText }: { onText?: (t: string) => void }) {
  const [text, setText] = useState("a = 1");
  return <>
    <button type="button" onClick={() => setText("b = 2\nc = 3")}>outside</button>
    <CodeEditor label="box" value={text} rows={3} onChange={t => { setText(t); onText?.(t); }} />
  </>;
}

it("reports what is typed and takes a value given from outside", () => {
  const seen: string[] = [];
  render(<Host onText={t => seen.push(t)} />);
  const box = screen.getByRole("textbox", { name: "box" });
  expect(scriptOf(box)).toBe("a = 1");
  typeScript(box, "a = 12");
  expect(seen).toEqual(["a = 12"]);
  expect(scriptOf(box)).toBe("a = 12");
  // A value from outside is written in and is not reported back as a change.
  fireEvent.click(screen.getByRole("button", { name: "outside" }));
  expect(scriptOf(box)).toBe("b = 2\nc = 3");
  expect(seen).toEqual(["a = 12"]);
  // Typing goes on from there.
  typeScript(box, "b = 2\nc = 33");
  expect(seen.at(-1)).toBe("b = 2\nc = 33");
});

it("does not undo typing when the caller gives back an older text", () => {
  // The caller's echo of the first keystroke arrives after the second was typed.
  let set: (t: string) => void = () => {};
  function Late() {
    const [text, setText] = useState("");
    set = setText;
    return <CodeEditor label="box" value={text} rows={3} onChange={() => {}} />;
  }
  render(<Late />);
  const box = screen.getByRole("textbox", { name: "box" });
  typeScript(box, "a");
  typeScript(box, "ab");
  act(() => set("a"));
  expect(scriptOf(box)).toBe("ab");
  expect(selectionOf(box)).toEqual([2, 2]);
});

afterEach(() => { document.body.innerHTML = ""; });

/** An element fixed over the page, whose box is given (jsdom lays nothing out). */
function fixedBox(className: string, top: number, bottom: number, position = "fixed") {
  const el = document.createElement("div");
  el.className = className;
  el.style.position = position;
  el.getBoundingClientRect = () => ({ top, bottom, left: 0, right: 100, width: 100, height: bottom - top, x: 0, y: top, toJSON: () => ({}) });
  document.body.appendChild(el);
}

it("keeps a line typed near the foot of the script above what is fixed over the page: the strip, the save bar, and under the row of sections", () => {
  // Nothing fixed: no margin.
  expect(caretMargins()).toEqual({ top: 0, bottom: 0 });
  fixedBox("strategy-section-nav", 0, 48, "sticky");
  fixedBox("strategy-save-bar", innerHeight - 59, innerHeight);
  expect(caretMargins()).toEqual({ top: 56, bottom: 67 });
  // A strip over the save bar: the higher of the two counts.
  fixedBox("strategy-pane", innerHeight - 400, innerHeight - 59);
  expect(caretMargins()).toEqual({ top: 56, bottom: 408 });
  // Not fixed (side by side, or the plain order under the script): it is not in the way.
  document.body.innerHTML = "";
  fixedBox("strategy-pane", innerHeight - 400, innerHeight - 59, "relative");
  expect(caretMargins().bottom).toBe(0);
});

/** A box that says where its caret is (the layout is not made in jsdom). */
/** An editor whose own box shows `shown` (default: the whole window) and whose caret is at the given rows. */
const caretAt = (top: number, bottom: number, shown = { top: 0, bottom: innerHeight }) => ({ dom: document.body, scrollDOM: { getBoundingClientRect: () => shown }, state: { selection: { main: { head: 0 } } }, coordsAtPos: () => ({ top, bottom }) }) as unknown as EditorView;

it("moves the window by what the caret is out of the part that shows: down behind the strip, up behind the row of sections, and not when it is in", () => {
  fixedBox("strategy-section-nav", 0, 48, "sticky");
  fixedBox("strategy-pane", innerHeight - 400, innerHeight - 59);
  fixedBox("strategy-save-bar", innerHeight - 59, innerHeight);
  const scroll = vi.spyOn(window, "scrollBy").mockImplementation(() => undefined);
  const floor = innerHeight - 408;
  // Behind the strip: down by what it is out by (the line's foot to the margin above the strip).
  keepCaretInView(caretAt(floor + 20, floor + 40));
  expect(scroll).toHaveBeenLastCalledWith(0, 40);
  // Behind the row of sections: up.
  keepCaretInView(caretAt(10, 30));
  expect(scroll).toHaveBeenLastCalledWith(0, -46);
  // In view: nothing.
  scroll.mockClear();
  keepCaretInView(caretAt(200, 220));
  expect(scroll).not.toHaveBeenCalled();
  // A line the box itself has not scrolled to (above or under what its own height shows) is the box's: the window stays.
  keepCaretInView(caretAt(10, 30, { top: 67, bottom: 244 }));
  keepCaretInView(caretAt(floor + 20, floor + 40, { top: 67, bottom: 244 }));
  expect(scroll).not.toHaveBeenCalled();
  scroll.mockRestore();
});
