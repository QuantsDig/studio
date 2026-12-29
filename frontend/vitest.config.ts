import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  // A test may wait several times, each up to the 15 s of test-setup.ts (asyncUtilTimeout): the whole test gets room for a few of them.
  test: { environment: "jsdom", setupFiles: ["./src/test-setup.ts"], testTimeout: 60000 },
});
