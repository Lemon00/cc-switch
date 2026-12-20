import { describe, expect, it } from "vitest";
import { extractProviderBaseUrl } from "@/utils/providerConfigUtils";
describe("extractProviderBaseUrl", () => {
  it.each([
    [
      "claude",
      { env: { ANTHROPIC_BASE_URL: "https://claude.example.com" } },
      "https://claude.example.com",
    ],
    [
      "agy",
      { env: { GOOGLE_GEMINI_BASE_URL: "https://agy.example.com" } },
      "https://agy.example.com",
    ],
    [
      "codex",
      {
        auth: {},
        config: [
          'model_provider = "custom"',
          "",
          "[model_providers.custom]",
          'base_url = "https://codex.example.com/v1"',
        ].join("\n"),
      },
      "https://codex.example.com/v1",
    ],
    [
      "opencode",
      { settings: { baseURL: "https://opencode.example.com/v1" } },
      "https://opencode.example.com/v1",
    ],
    [
      "dsh",
      { options: { baseURL: "https://dsh.example.com/v1" } },
      "https://dsh.example.com/v1",
    ],
    [
      "baseUrl",
      { baseUrl: "https://api.example.com/v1" },
      "https://api.example.com/v1",
    ],
    [
      "base_url",
      { base_url: "https://api.example.com/v1" },
      "https://api.example.com/v1",
    ],
  ])("reads the %s shape", (app, settingsConfig, expected) => {
    expect(extractProviderBaseUrl(settingsConfig, app)).toBe(expected);
  });
  it("returns undefined for official providers without an address", () => {
    expect(extractProviderBaseUrl({ env: {} })).toBeUndefined();
    expect(extractProviderBaseUrl({ auth: {}, config: "" })).toBeUndefined();
    expect(extractProviderBaseUrl(undefined)).toBeUndefined();
  });
  it("reads credentials from a full OpenCode config by provider ID", () => {
    expect(
      extractProviderBaseUrl(
        {
          providers: {
            custom: {
              package: "aisdk:@ai-sdk/openai-compatible",
              settings: { baseURL: "https://example.com/v1" },
            },
          },
        },
        "opencode",
        "custom",
      ),
    ).toBe("https://example.com/v1");
  });
});
