import { configDefaults, defineWorkspace } from "vitest/config";

// Only browser-independent tests belong here. Unmatched tests keep the DOM
// environment and its existing mocks, including .ts browser tests.
const logicTests = [
  "{src,tests}/config/*.test.ts",
  "tests/types/*.test.ts",
  "src/utils/*.test.ts",
  "src/lib/version.test.ts",
  "src/lib/utils/base64.test.ts",
  "tests/utils/{deepClone,deepLinkConfigPreview,errorUtils,omoConfig,providerConfigUtils.baseUrl,providerConfigUtils.bedrock,providerConfigUtils.codex,providerMetaUtils,providerRouting.contract,routeSwitchNotification,textNormalization,usageDisplay,claudeEditorOverlay}.test.ts",
  "tests/lib/{cn,modelMetadata,modelsDevPricing,requestOverrides,usageRange}.test.ts",
];

export default defineWorkspace([
  {
    extends: "./vitest.config.ts",
    test: {
      name: "logic",
      environment: "node",
      include: logicTests,
    },
  },
  {
    extends: "./vitest.config.ts",
    test: {
      name: "ui",
      environment: "jsdom",
      include: ["{src,tests}/**/*.{test,spec}.{ts,tsx,js,jsx}"],
      exclude: [...configDefaults.exclude, ...logicTests],
      setupFiles: ["./tests/setupGlobals.ts", "./tests/setupTests.ts"],
    },
  },
]);
