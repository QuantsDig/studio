import { defineConfig, loadEnv } from "vite";
import react from "@vitejs/plugin-react";
import { gzipCopies } from "./gzip-copies.mjs";
import { apiTarget } from "./dev-proxy.mjs";

// `npm run dev` serves the screen on 5173 and forwards the API to a Service started by
// `quantsdig start`, at the port that Service reads (QUANTSDIG_PORT, or QRP_PORT; default 8000: dev-proxy.mjs).
export default defineConfig(({ mode }) => ({
  plugins: [react(), gzipCopies()],
  // The empty prefix reads every variable (the screen's TypeScript has no `process`).
  server: { host: "127.0.0.1", port: 5173, proxy: { "/api": apiTarget(loadEnv(mode, ".", "")) } },
}));
