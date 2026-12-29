/** The text between the parentheses of the first `name(` that starts a line of the script, with the line breaks made single spaces (nothing when the call is not there or not closed). */
function callArguments(script: string, name: string): string | undefined {
  const start = new RegExp(`^${name}\\(`, "m").exec(script);
  if (!start) return undefined;
  let depth = 1;
  let at = start.index + start[0].length;
  const from = at;
  for (; at < script.length && depth > 0; at++) {
    const c = script[at];
    if (c === "(") depth++;
    else if (c === ")") depth--;
    else if (c === "#") { while (at < script.length && script[at] !== "\n") at++; }
  }
  if (depth !== 0) return undefined;
  return script.slice(from, at - 1).split("\n").map(line => line.replace(/#.*$/, "").trim()).filter(Boolean).join(" ");
}

const clip = (text: string, length: number) => text.length > length ? `${text.slice(0, length)}…` : text;

/** What the script buys and sells on, as it is written (`entry(…)` and `exit(…)`), cut to a line each; the full text is `full`. A fact of the script: no reading of it. */
export function conditionSummary(script: string, length = 60): { buy?: string; sell?: string; full: { buy?: string; sell?: string } } {
  const buy = callArguments(script, "entry");
  const sell = callArguments(script, "exit");
  return { buy: buy && clip(buy, length), sell: sell && clip(sell, length), full: { buy, sell } };
}
