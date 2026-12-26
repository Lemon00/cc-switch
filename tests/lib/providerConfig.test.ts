import { describe, expect, it } from "vitest";
import {
  getOpencodeDeclaredModels,
  getOpencodeProviderDeclaration,
  getOpencodeProviderOptions,
  hasNativeOpencodeDefinition,
  hasOpencodeDefinition,
  isNativeOpencodeConfig,
} from "@/lib/providerConfig";

describe("OpenCode provider definitions", () => {
  it.each(["", "   "])(
    "does not count a blank ID %j as an enabled model",
    (id) => {
      const empty = { package: "aisdk:@ai-sdk/openai", models: { [id]: {} } };
      expect(hasOpencodeDefinition(empty)).toBe(false);
      expect(
        getOpencodeDeclaredModels("demo", {
          ...empty,
          models: { ...empty.models, real: { name: "Real" } },
        }),
      ).toEqual([{ id: "real", name: "Real" }]);
    },
  );
  it("excludes malformed and disabled model declarations", () => {
    expect(
      getOpencodeDeclaredModels("a", {
        models: {
          a: null,
          b: 2,
          c: [],
          d: { disabled: true },
          e: { name: "Model" },
        },
      }),
    ).toEqual([{ id: "e", name: "Model" }]);
  });
  it("requires at least one enabled model", () => {
    expect(
      hasOpencodeDefinition({
        package: "aisdk:@ai-sdk/openai-compatible",
        models: { disabled: { disabled: true } },
      }),
    ).toBe(false);
    expect(
      hasOpencodeDefinition({
        package: "aisdk:@ai-sdk/openai-compatible",
        models: {
          disabled: { disabled: true },
          enabled: { disabled: false },
        },
      }),
    ).toBe(true);
  });

  it("rejects malformed model values before submit", () => {
    expect(
      hasOpencodeDefinition({
        package: "aisdk:@ai-sdk/openai-compatible",
        models: { malformed: "not a model object" },
      }),
    ).toBe(false);
  });

  it("checks enabled models in a pasted full V2 config", () => {
    const providerId = "custom";
    expect(
      hasNativeOpencodeDefinition(
        JSON.stringify({
          providers: {
            [providerId]: {
              package: "aisdk:@ai-sdk/openai-compatible",
              models: { m: { disabled: true } },
            },
          },
        }),
        providerId,
      ),
    ).toBe(false);
  });

  it("keeps V2 declaration extension keys from looking like a full config", () => {
    const fragment = {
      $schema: "https://example.test/provider.json",
      providers: { extension: { keep: true } },
      package: "aisdk:@ai-sdk/openai-compatible",
      settings: {
        baseURL: "https://provider.example/v1",
        apiKey: "test-key",
      },
      models: { model: { modelID: "model" } },
    };

    expect(getOpencodeProviderDeclaration(fragment, "custom")).toBe(fragment);
    expect(getOpencodeProviderOptions(fragment, "custom")).toEqual(
      fragment.settings,
    );
    expect(hasOpencodeDefinition(fragment)).toBe(true);
    expect(
      hasNativeOpencodeDefinition(JSON.stringify(fragment), "custom"),
    ).toBe(true);
  });

  it("reads credentials from a full V2 config", () => {
    const native = {
      $schema: "https://opencode.ai/config.json",
      providers: {
        custom: {
          package: "aisdk:@ai-sdk/openai-compatible",
          settings: {
            baseURL: "https://native.example/v1",
            apiKey: "native-key",
          },
          models: { model: { name: "Model" } },
        },
      },
    };
    expect(isNativeOpencodeConfig(JSON.stringify(native), "custom")).toBe(true);
    expect(getOpencodeProviderOptions(native, "custom")).toEqual({
      baseURL: "https://native.example/v1",
      apiKey: "native-key",
    });
  });

  it("does not recognize the legacy provider root as native config", () => {
    const legacy = JSON.stringify({
      provider: {
        custom: {
          npm: "@ai-sdk/openai-compatible",
          options: { baseURL: "https://legacy.example/v1" },
        },
      },
    });
    expect(isNativeOpencodeConfig(legacy, "custom")).toBe(false);
    expect(getOpencodeProviderDeclaration(JSON.parse(legacy), "custom")).toBe(
      undefined,
    );
    expect(
      isNativeOpencodeConfig(
        JSON.stringify({
          npm: "@ai-sdk/openai-compatible",
          options: { baseURL: "https://legacy.example/v1" },
        }),
      ),
    ).toBe(false);
    expect(
      isNativeOpencodeConfig(
        JSON.stringify({
          providers: { custom: { npm: "@ai-sdk/openai-compatible" } },
        }),
        "custom",
      ),
    ).toBe(false);
    expect(
      isNativeOpencodeConfig(
        JSON.stringify({
          providers: { custom: { api: "openai" } },
        }),
        "custom",
      ),
    ).toBe(false);
    expect(getOpencodeProviderDeclaration({ providers: {} }, "__proto__")).toBe(
      undefined,
    );
  });

  // Keep these fixtures in sync with Rust `provider_fragment_contract_matches_frontend`.
  it("matches the Rust fragment contract for extension keys and full configs", () => {
    const extensionProviderFragment = {
      provider: "extension-value",
      package: "@opencode/ai/providers/openai-compatible",
      settings: { baseURL: "https://example.test/v1" },
      models: { m: { modelID: "m" } },
    };
    expect(
      getOpencodeProviderDeclaration(extensionProviderFragment, "shared"),
    ).toEqual(extensionProviderFragment);
    expect(
      isNativeOpencodeConfig(
        JSON.stringify(extensionProviderFragment),
        "shared",
      ),
    ).toBe(true);
    expect(
      hasNativeOpencodeDefinition(
        JSON.stringify(extensionProviderFragment),
        "shared",
      ),
    ).toBe(true);
    expect(
      getOpencodeProviderOptions(extensionProviderFragment, "shared"),
    ).toEqual({ baseURL: "https://example.test/v1" });

    const optionsAndFullConfig = {
      options: { note: "top-level" },
      providers: {
        shared: { package: "custom" },
      },
    };
    expect(
      getOpencodeProviderDeclaration(optionsAndFullConfig, "shared"),
    ).toEqual({ package: "custom" });

    // Structural declaration keys also win over a top-level `provider` string key.
    const withProvidersAndExtension = {
      ...extensionProviderFragment,
      providers: { other: { package: "other" } },
    };
    expect(
      getOpencodeProviderDeclaration(withProvidersAndExtension, "other"),
    ).toEqual(withProvidersAndExtension);

    // A bare `provider` root without declaration keys is still rejected.
    expect(
      getOpencodeProviderDeclaration(
        { provider: "extension-value", options: {} },
        "shared",
      ),
    ).toBeUndefined();
    expect(
      getOpencodeProviderDeclaration({ providers: { shared: 5 } }, "shared"),
    ).toBeUndefined();
    expect(getOpencodeProviderDeclaration(5, "shared")).toBeUndefined();
    expect(
      getOpencodeProviderDeclaration(
        { npm: "@ai-sdk/openai-compatible", package: "custom" },
        "shared",
      ),
    ).toBeUndefined();
  });
});
