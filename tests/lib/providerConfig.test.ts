import { describe, expect, it } from "vitest";
import {
  getOpencodeProviderDeclaration,
  getOpencodeProviderFormat,
  getOpencodeProviderOptions,
  hasNativeOpencodeDefinition,
  hasOpencodeDefinition,
  isNativeOpencodeConfig,
} from "@/lib/providerConfig";

describe("OpenCode provider definitions", () => {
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
    expect(getOpencodeProviderFormat(fragment, "custom")).toBe("v2");
    expect(getOpencodeProviderOptions(fragment, "custom")).toEqual(
      fragment.settings,
    );
    expect(hasOpencodeDefinition(fragment)).toBe(true);
    expect(
      hasNativeOpencodeDefinition(JSON.stringify(fragment), "custom"),
    ).toBe(true);
  });

  it("preserves V1 format and reads credentials from full V1 and V2 configs", () => {
    const legacy = {
      provider: {
        custom: {
          npm: "@ai-sdk/openai-compatible",
          options: {
            baseURL: "https://legacy.example/v1",
            apiKey: "legacy-key",
          },
          models: { model: { name: "Model" } },
        },
      },
    };
    expect(getOpencodeProviderFormat(legacy, "custom")).toBe("v1");
    expect(isNativeOpencodeConfig(JSON.stringify(legacy), "custom")).toBe(
      false,
    );
    expect(getOpencodeProviderOptions(legacy, "custom")).toEqual({
      baseURL: "https://legacy.example/v1",
      apiKey: "legacy-key",
    });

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
    expect(getOpencodeProviderFormat(native, "custom")).toBe("v2");
    expect(isNativeOpencodeConfig(JSON.stringify(native), "custom")).toBe(true);
    expect(getOpencodeProviderOptions(native, "custom")).toEqual({
      baseURL: "https://native.example/v1",
      apiKey: "native-key",
    });
  });
});
