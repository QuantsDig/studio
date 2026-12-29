// Where `npm run dev` sends /api (vite.config.ts). Plain JavaScript, as gzip-copies.mjs: the screen's TypeScript has no Node types.

/**
 * The Service the dev server forwards to: `127.0.0.1` at the port the Service reads for itself (`QUANTSDIG_PORT`, or `QRP_PORT`, its
 * name before; crates/qrp-cli/src/home.rs `variable`), 8000 when neither is set. An empty value counts as not set; both set to
 * different values, or a value that is not a port, throws (the Service refuses the same). The Service on 8000 may be the one a person
 * really uses (README "homeとport"), so a dev screen is never sent anywhere the person did not name.
 *
 * @param {Record<string, string | undefined>} env
 * @returns {string}
 */
export function apiTarget(env) {
  const read = name => (env[name] === "" ? undefined : env[name]);
  const [a, b] = [read("QUANTSDIG_PORT"), read("QRP_PORT")];
  if (a !== undefined && b !== undefined && a !== b) throw new Error("QUANTSDIG_PORT and QRP_PORT are both set and differ; set one of them");
  const text = a ?? b ?? "8000";
  const port = Number(text);
  if (!/^\d+$/.test(text) || port < 1 || port > 65535) throw new Error(`QUANTSDIG_PORT=${text} is not a port number`);
  return `http://127.0.0.1:${port}`;
}
