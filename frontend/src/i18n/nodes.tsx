import { Fragment, type ReactNode } from "react";
import { t, type MessageKey } from "./index";

/**
 * `t` for a text that holds elements: the `{name}` places take a node (a `<code>`, a link) in the order the language needs. A place with no
 * node is left as it is, like `fill`. Draw the component with `useT()` so that it follows the language.
 */
export function tn(key: MessageKey, nodes: Record<string, ReactNode>): ReactNode {
  return t(key).split(/(\{\w+\})/).map((part, i) => {
    const name = /^\{(\w+)\}$/.exec(part)?.[1];
    return <Fragment key={i}>{name !== undefined && name in nodes ? nodes[name] : part}</Fragment>;
  });
}
