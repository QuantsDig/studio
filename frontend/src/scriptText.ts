/**
 * Plain reading of a script's text, without the editor: kept apart from DslEditor.tsx so that a screen that only reads a script (the
 * operations, the instrument trace) does not load the editor (CodeMirror) with it.
 */

/** Where a `#` comment starts in `line` (not inside a string), or -1. */
export function commentStart(line: string): number {
  let quoted = false;
  for (let i = 0; i < line.length; i++) {
    if (line[i] === "\"") quoted = !quoted;
    else if (!quoted && line[i] === "#") return i;
  }
  return -1;
}

/** The script without its comments, `@comment` lines, blank lines and trailing spaces: what its meaning is made of (a comment edit does not change it, so it need not run again). */
export function withoutComments(script: string): string {
  return script.split("\n").filter(line => !line.trimStart().startsWith("@")).map(line => { const at = commentStart(line); return (at < 0 ? line : line.slice(0, at)).trimEnd(); }).filter(line => line !== "").join("\n");
}
