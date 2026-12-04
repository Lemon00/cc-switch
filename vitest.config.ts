import path from "node:path";
import { defineConfig } from "vitest/config";

export default defineConfig({
  // Tests need JSX transformation, not React Fast Refresh/Babel startup. Using
  // Vitest's own transformer also avoids mixing the app's Vite plugin types.
  esbuild: { jsx: "automatic" },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
  test: {
    // Project-specific arrays live in the workspace: extending a Vite config
    // concatenates include/setupFiles instead of replacing them.
    globals: true,
    // DOM-heavy suites compete for memory/CPU at the default CPU-count limit.
    // CLI overrides remain available for machines with different resources.
    maxWorkers: 2,
    minWorkers: 1,
    coverage: {
      reporter: ["text", "lcov"],
    },
  },
});
