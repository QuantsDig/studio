import { forwardRef, useEffect, useImperativeHandle, useMemo, useRef } from "react";
import { Annotation, Compartment, EditorState, Prec, type Extension } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin, keymap, type DecorationSet, type ViewUpdate } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, insertNewline } from "@codemirror/commands";
import { FALLBACK_KEYWORDS, highlightLine } from "./dslHighlight";

/**
 * The script text box: CodeMirror 6 with the plain text box's behaviour (no auto-indent, no brackets
 * closed for one, Tab leaves the box unless the caller takes it) and the colouring of `dslHighlight`.
 * The caller keeps the text (`value` / `onChange`) and the completion list; this part is the text,
 * the selection and the colours.
 */

/** A change the caller made itself (the value given from outside, a selection moved by the caller): not reported back. */
const Quiet = Annotation.define<boolean>();

export type CodeEditorHandle = {
  /** Replace `from`–`to` with `insert` and put the caret at `caret` (reported like typing). */
  edit: (from: number, to: number, insert: string, caret: number) => void;
  /** Select a span (UTF-16 offsets) and focus the box; the caller is not told. */
  select: (from: number, to: number) => void;
  focus: () => void;
  /** Where the caret is, in the box's own coordinates (px from its top left; `bottom` is the bottom of the caret's line) and how much room there is under and over that line, and to the right of the caret, in the window. Undefined where nothing is laid out. */
  caretBox: () => { left: number; top: number; bottom: number; below: number; above: number; right: number; boxLeft: number } | undefined;
};

/**
 * Where the caret must not be scrolled to: under what is fixed over the page. Above it the section row that stays at the top, below it the strip
 * of the 確認 and 試算 and the save bar (a line typed near the foot of the script stays above them, not behind them). Pixels from the window's edges.
 */
export function caretMargins(doc: Document = document): { top: number; bottom: number } {
  const room = 8;
  const nav = doc.querySelector(".strategy-section-nav")?.getBoundingClientRect();
  let bottom = 0;
  for (const el of doc.querySelectorAll(".strategy-pane, .strategy-save-bar")) {
    if (getComputedStyle(el).position !== "fixed") continue;
    const rect = el.getBoundingClientRect();
    if (rect.height > 0) bottom = Math.max(bottom, (doc.defaultView?.innerHeight ?? 0) - rect.top + room);
  }
  return { top: nav && nav.bottom > 0 ? Math.round(nav.bottom + room) : 0, bottom: Math.round(bottom) };
}

/** Moves the window by what the caret is out of the part that shows (under the row of sections, over the strip and the save bar), once the box has scrolled itself. */
export function keepCaretInView(editor: EditorView): void {
  if (!editor.dom.isConnected) return;
  let at: { top: number; bottom: number } | null = null;
  try { at = editor.coordsAtPos(editor.state.selection.main.head); } catch { at = null; }
  if (!at) return;
  // A line the box has not scrolled to yet (above or under what its own height shows) is the box's to bring in: moving the window for it would take the box out of the room.
  const shown = editor.scrollDOM.getBoundingClientRect();
  if (at.bottom <= shown.top + 1 || at.top >= shown.bottom - 1) return;
  const { top, bottom } = caretMargins();
  const low = at.bottom - (window.innerHeight - bottom);
  const high = top - at.top;
  // The foot first: when the room is smaller than the line, the line is kept above what is fixed at the foot.
  if (low > 0) window.scrollBy(0, Math.ceil(low));
  else if (high > 0) window.scrollBy(0, -Math.ceil(high));
}

type Props = {
  value: string;
  onChange: (value: string) => void;
  /** Told where the caret is after a change or a move by the person. */
  onCaret?: (caret: number) => void;
  /** A key before the box takes it: true when the caller handled it (then the box does nothing). */
  onKey?: (event: KeyboardEvent) => boolean;
  onBlur?: () => void;
  readOnly?: boolean;
  label: string;
  invalid?: boolean;
  listId?: string;
  /** The words coloured as keywords. */
  keywords?: readonly string[];
  /** The fewest lines shown. */
  rows: number;
};

function highlighter(keywords: ReadonlySet<string>): Extension {
  const marks: Record<string, Decoration> = {};
  const mark = (cls: string) => (marks[cls] ??= Decoration.mark({ class: cls }));
  function build(view: EditorView): DecorationSet {
    const ranges = [];
    for (let n = 1; n <= view.state.doc.lines; n++) {
      const line = view.state.doc.line(n);
      for (const t of highlightLine(line.text, keywords)) ranges.push(mark(t.cls).range(line.from + t.from, line.from + t.to));
    }
    return Decoration.set(ranges, true);
  }
  return ViewPlugin.fromClass(class {
    decorations: DecorationSet;
    constructor(view: EditorView) { this.decorations = build(view); }
    update(update: ViewUpdate) { if (update.docChanged) this.decorations = build(update.view); }
  }, { decorations: plugin => plugin.decorations });
}

export const CodeEditor = forwardRef<CodeEditorHandle, Props>(function CodeEditor(props, ref) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | undefined>(undefined);
  const quietFocus = useRef(false);
  // The latest props for the handlers, which are made once.
  const latest = useRef(props);
  latest.current = props;
  // What this box reported and the caller has not given back yet: a late echo of it is not a change from outside.
  const reported = useRef<string[]>([]);
  const attributes = useRef(new Compartment());
  const colours = useRef(new Compartment());
  const writable = useRef(new Compartment());
  const keywordSet = useMemo(() => new Set(props.keywords ?? FALLBACK_KEYWORDS), [(props.keywords ?? FALLBACK_KEYWORDS).join(" ")]);

  const attrs = (p: Props) => EditorView.contentAttributes.of({
    "aria-label": p.label,
    "aria-invalid": String(!!p.invalid),
    "aria-autocomplete": "list",
    ...(p.listId ? { "aria-controls": p.listId } : {}),
    ...(p.readOnly ? { "aria-readonly": "true" } : {}),
    spellcheck: "false",
    autocapitalize: "off",
    autocorrect: "off",
  });

  useEffect(() => {
    const state = EditorState.create({
      doc: props.value,
      extensions: [
        history(),
        Prec.high(keymap.of([{ key: "Enter", run: insertNewline }])),
        keymap.of([...defaultKeymap, ...historyKeymap]),
        EditorView.lineWrapping,
        // (no scrollMargins: CodeMirror applies them to the box's own scrolling as well, where a margin as big as the strip made it scroll the wrong way; the window is moved by keepCaretInView)
        attributes.current.of(attrs(props)),
        writable.current.of(EditorState.readOnly.of(!!props.readOnly)),
        colours.current.of(highlighter(keywordSet)),
        // Before the keymaps above, so that the completion list takes the arrows, Tab and Escape.
        Prec.highest(EditorView.domEventHandlers({
          keydown: event => latest.current.onKey?.(event) ?? false,
          blur: () => { latest.current.onBlur?.(); return false; },
          focus: (_event, editor) => { if (!quietFocus.current) latest.current.onCaret?.(editor.state.selection.main.head); return false; },
        })),
        EditorView.updateListener.of(update => {
          if (update.transactions.some(t => t.annotation(Quiet))) return;
          if (update.docChanged) {
            const text = update.state.doc.toString();
            reported.current.push(text);
            latest.current.onChange(text);
          }
          if (update.docChanged || update.selectionSet) latest.current.onCaret?.(update.state.selection.main.head);
          // Where the box does not do it (the lines of a long script scroll in the box itself, which can leave the caret behind a fixed strip, or
          // above the row of sections), the window is moved by what the caret is out by.
          if ((update.docChanged || update.selectionSet) && update.view.hasFocus) requestAnimationFrame(() => keepCaretInView(update.view));
        }),
      ],
    });
    const editor = new EditorView({ state, parent: host.current! });
    view.current = editor;
    return () => { editor.destroy(); view.current = undefined; };
  }, []);

  // A value from outside (a version loaded, a snippet written by the caller): written into the box. A late
  // echo of what the box itself reported is skipped: it must not undo what was typed since.
  useEffect(() => {
    const editor = view.current;
    if (!editor) return;
    const doc = editor.state.doc.toString();
    if (props.value === doc) { reported.current = []; return; }
    if (reported.current.includes(props.value)) return;
    reported.current = [];
    const anchor = Math.min(editor.state.selection.main.anchor, props.value.length);
    editor.dispatch({ changes: { from: 0, to: doc.length, insert: props.value }, selection: { anchor }, annotations: Quiet.of(true) });
  }, [props.value]);

  useEffect(() => {
    view.current?.dispatch({ effects: [
      attributes.current.reconfigure(attrs(props)),
      writable.current.reconfigure(EditorState.readOnly.of(!!props.readOnly)),
    ] });
  }, [props.label, props.invalid, props.listId, props.readOnly]);

  useEffect(() => {
    view.current?.dispatch({ effects: colours.current.reconfigure(highlighter(keywordSet)) });
  }, [keywordSet]);

  useImperativeHandle(ref, () => ({
    edit(from, to, insert, caret) {
      const editor = view.current;
      if (!editor) return;
      editor.dispatch({ changes: { from, to, insert }, selection: { anchor: caret }, userEvent: "input.complete" });
      editor.focus();
    },
    select(from, to) {
      const editor = view.current;
      if (!editor) return;
      const size = editor.state.doc.length;
      editor.dispatch({ selection: { anchor: Math.min(from, size), head: Math.min(to, size) }, scrollIntoView: true, annotations: Quiet.of(true) });
      quietFocus.current = true;
      editor.focus();
      quietFocus.current = false;
    },
    focus() { view.current?.focus(); },
    caretBox() {
      const editor = view.current, el = host.current;
      if (!editor || !el) return undefined;
      let at: { left: number; top: number; bottom: number } | null = null;
      try { at = editor.coordsAtPos(editor.state.selection.main.head); } catch { at = null; }
      if (!at) return undefined;
      const box = el.getBoundingClientRect();
      // What is in the way below: the window's foot, or the top of a strip fixed above it (the 確認 and 試算 of a narrow window, PreviewPane.tsx).
      const floor = () => {
        const strip = document.querySelector(".strategy-pane");
        return strip && getComputedStyle(strip).position === "fixed" ? Math.min(window.innerHeight, strip.getBoundingClientRect().top) : window.innerHeight;
      };
      // `right`: the room from the caret to the right edge of the window; `boxLeft`: where the box starts in the window.
      return { left: at.left - box.left, top: at.top - box.top, bottom: at.bottom - box.top, below: floor() - at.bottom, above: at.top, right: document.documentElement.clientWidth - at.left, boxLeft: box.left };
    },
  }), []);

  return <div
    ref={host}
    className="dsl-source"
    data-invalid={props.invalid ? "true" : undefined}
    style={{ "--dsl-rows": Math.max(props.rows, 1) } as React.CSSProperties}
  />;
});
