import { healthApi } from "./api";

/**
 * The features this build of the Service keeps shut (runtime.md 1.11, `GET /api/health` `shut`, 旧番号 1444): today `crypto` in the builds
 * handed out. Read once; a Service of an earlier build says nothing of it and keeps nothing shut. A failed read is asked again next time.
 */
let asked: Promise<string[]> | undefined;
export function shutFeatures(): Promise<string[]> {
  asked ??= healthApi.get().then(h => Array.isArray(h.shut) ? h.shut.filter((s): s is string => typeof s === "string") : [], () => { asked = undefined; return []; });
  return asked;
}
/** For the tests: forget what was read. */
export function forgetShut(): void { asked = undefined; }
