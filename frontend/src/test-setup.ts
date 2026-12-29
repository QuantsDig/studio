import "@testing-library/jest-dom/vitest";
import { afterEach, beforeEach } from "vitest";
import { forgetPairs } from "./api";
import { cleanup, configure } from "@testing-library/react";

// A test waits for what it expects (findBy, waitFor) up to this long. The default 1 s is enough alone but not when the machine is busy (the other checks of check.sh run beside it, or a single core is shared); a test that is wrong still fails, a little later.
// 8 s was not enough twice on the production Mac under load (2026-11-23: Strategies.test.tsx "evaluates every instrument with the parameter values typed…", about 2–4 s alone here, timed out at 8.3 s there); 15 s leaves room for a few times that.
configure({ asyncUtilTimeout: 15000 });

afterEach(() => cleanup());
// The pairs read in the last 5 s are shared (api.ts): every test asks its own stubbed Service.
beforeEach(() => forgetPairs());
afterEach(() => forgetPairs());

// jsdom has no <dialog> modal behaviour; opening sets `open` as a browser would.
HTMLDialogElement.prototype.showModal = function () {
  this.setAttribute("open", "");
};
HTMLDialogElement.prototype.close = function () {
  this.removeAttribute("open");
};

// jsdom has no layout; CodeMirror (the script text box) measures text with these. Empty boxes are what it can take.
const noRects = Object.assign([], { item: () => null }) as unknown as DOMRectList;
const zeroRect = () => ({ x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: () => ({}) }) as DOMRect;
Range.prototype.getClientRects = () => noRects;
Range.prototype.getBoundingClientRect = zeroRect;
// jsdom does not scroll; a screen that moves to a section by scrolling asks for it all the same.
Element.prototype.scrollIntoView = function () {};
