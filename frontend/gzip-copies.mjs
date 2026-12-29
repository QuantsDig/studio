// The build's gzipped copies (vite.config.ts). Plain JavaScript: the screen's TypeScript has no Node types.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { gzipSync, constants } from "node:zlib";

/**
 * A gzipped copy (`<file>.gz`) beside each built script, style and SVG of 1 KiB or more. The Service sends the copy to a browser on
 * another machine or behind `tailscale serve` (crates/qrp-cli/src/api.rs `static_file`): it has no compression of its own (runtime.md
 * 1.2, no crate added), and the screen's files are about a third of their size gzipped. This machine's own screen gets the files as
 * they are.
 *
 * @returns {import("vite").Plugin}
 */
export function gzipCopies() {
  return {
    name: "qrp-gzip-copies",
    apply: "build",
    /** @param {import("rolldown").NormalizedOutputOptions} options @param {import("rolldown").OutputBundle} bundle */
    writeBundle(options, bundle) {
      const dir = options.dir ?? "dist";
      for (const [name, item] of Object.entries(bundle)) {
        if (!name.startsWith("assets/") || !/\.(js|css|svg)$/.test(name)) continue;
        const bytes = item.type === "chunk" ? Buffer.from(item.code) : Buffer.from(item.source);
        if (bytes.length < 1024) continue;
        writeFileSync(join(dir, `${name}.gz`), gzipSync(bytes, { level: constants.Z_BEST_COMPRESSION }));
      }
    },
  };
}
