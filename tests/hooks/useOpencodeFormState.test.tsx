import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useOpencodeFormState } from "@/components/providers/forms/hooks/useOpencodeFormState";
const renderOpencodeFormState = (
  initialSettingsConfig: Record<string, unknown>,
) => {
  let settingsConfig = JSON.stringify(initialSettingsConfig);
  const onSettingsConfigChange = vi.fn((nextConfig: string) => {
    settingsConfig = nextConfig;
  });
  const hook = renderHook(() =>
    useOpencodeFormState({
      appId: "opencode",
      initialData: { settingsConfig: initialSettingsConfig },
      onSettingsConfigChange,
      getSettingsConfig: () => settingsConfig,
    }),
  );
  return {
    ...hook,
    onSettingsConfigChange,
    getSettingsConfig: () => settingsConfig,
  };
};
describe("useOpencodeFormState", () => {
  it("edits an existing built-in override without inventing a package or models", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      name: "OpenCode Go",
      settings: { apiKey: "test-key" },
    });
    expect(result.current.opencodePackage).toBe("");
    expect(result.current.opencodeModels).toEqual({});
    act(() => result.current.handleOpencodeApiKeyChange("edited-test-key"));
    expect(JSON.parse(getSettingsConfig())).toEqual({
      name: "OpenCode Go",
      settings: { apiKey: "edited-test-key" },
    });
  });
  it("hydrates provider headers from settings", () => {
    const { result } = renderOpencodeFormState({
      package: "@opencode/ai/providers/openai-compatible",
      settings: {
        headers: {
          "HTTP-Referer": "https://cc-switch.app",
          "X-Title": "CC Switch",
        },
      },
      models: {},
    });
    expect(result.current.opencodeHeaders).toEqual({
      "HTTP-Referer": "https://cc-switch.app",
      "X-Title": "CC Switch",
    });
  });
  it("keeps V2 headers at the declaration level across JSON reload, clearing and re-entry", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      settings: {},
    });
    const settings = { headers: { "X-SDK": "keep" } };
    act(() =>
      result.current.handleOpencodeJsonChange(
        JSON.stringify({ headers: { "X-Tenant": "native" }, settings }),
      ),
    );
    expect(result.current.opencodeHeaders).toEqual({ "X-Tenant": "native" });
    act(() => result.current.handleOpencodeHeadersChange({}));
    expect(JSON.parse(getSettingsConfig())).toEqual({ headers: {}, settings });
    act(() =>
      result.current.handleOpencodeHeadersChange({ "X-Region": "new" }),
    );
    expect(JSON.parse(getSettingsConfig())).toEqual({
      headers: { "X-Region": "new" },
      settings,
    });
  });
  it("writes provider headers to settings", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@opencode/ai/providers/openai-compatible",
      settings: {},
      models: {},
    });
    act(() => {
      result.current.handleOpencodeHeadersChange({
        "X-Title": "CC Switch",
      });
    });
    expect(JSON.parse(getSettingsConfig()).settings.headers).toEqual({
      "X-Title": "CC Switch",
    });
  });
  it("removes settings.headers when all provider headers are removed", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@opencode/ai/providers/openai-compatible",
      settings: {
        headers: {
          "X-Title": "CC Switch",
        },
      },
      models: {},
    });
    act(() => {
      result.current.handleOpencodeHeadersChange({});
    });
    expect(JSON.parse(getSettingsConfig()).settings.headers).toBeUndefined();
  });
  it("preserves legitimate headers whose names start with header-", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@opencode/ai/providers/openai-compatible",
      settings: {
        headers: {
          "header-version": "v1",
          "X-Title": "Old",
        },
      },
      models: {},
    });
    act(() => {
      result.current.handleOpencodeHeadersChange({
        "header-version": "v1",
        "X-Title": "New",
      });
    });
    expect(JSON.parse(getSettingsConfig()).settings.headers).toEqual({
      "header-version": "v1",
      "X-Title": "New",
    });
  });
  it("preserves legitimate options whose names start with option-", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@opencode/ai/providers/openai-compatible",
      settings: {
        "option-mode": "legacy",
        timeout: 100,
      },
      models: {},
    });
    act(() => {
      result.current.handleOpencodeExtraOptionsChange({
        "option-mode": "legacy",
        timeout: "200",
        "draft-option:123": "",
      });
    });
    expect(JSON.parse(getSettingsConfig()).settings).toEqual({
      "option-mode": "legacy",
      timeout: 200,
    });
  });
  it("keeps untouched extra option values verbatim when another option is edited", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@ai-sdk/openai",
      settings: {
        name: "123",
        flag: "false",
        missing: "null",
        list: "[]",
        map: "{}",
        timeout: 100,
      },
      models: { fixture: { name: "Fixture model" } },
    });
    act(() => {
      result.current.handleOpencodeExtraOptionsChange({
        ...result.current.opencodeExtraOptions,
        timeout: "200",
      });
    });
    expect(JSON.parse(getSettingsConfig()).settings).toEqual({
      name: "123",
      flag: "false",
      missing: "null",
      list: "[]",
      map: "{}",
      timeout: 200,
    });
  });
  it("keeps untouched extra option values verbatim when an option is added", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@ai-sdk/openai",
      settings: { name: "123", timeout: 100 },
      models: {},
    });
    act(() => {
      // Mirrors handleAddExtraOption: a draft row is appended to the map.
      result.current.handleOpencodeExtraOptionsChange({
        ...result.current.opencodeExtraOptions,
        "draft-option:123": "",
      });
    });
    expect(JSON.parse(getSettingsConfig()).settings).toEqual({
      name: "123",
      timeout: 100,
    });
  });
  it("keeps untouched extra option values verbatim when a different option is removed", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@ai-sdk/openai",
      settings: { name: "123", timeout: 100, legacy: "false" },
      models: {},
    });
    const rows = { ...result.current.opencodeExtraOptions };
    delete rows.legacy;
    act(() => {
      result.current.handleOpencodeExtraOptionsChange(rows);
    });
    expect(JSON.parse(getSettingsConfig()).settings).toEqual({
      name: "123",
      timeout: 100,
    });
  });
  it("removes extra options whose keys collide with Object.prototype properties", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@ai-sdk/openai",
      settings: {
        constructor: "custom-value",
        toString: "false",
        timeout: 100,
      },
      models: {},
    });
    const rows = { ...result.current.opencodeExtraOptions };
    // Mirrors handleRemoveExtraOption, which deletes by a runtime key.
    for (const key of ["constructor", "toString"]) delete rows[key];
    act(() => {
      result.current.handleOpencodeExtraOptionsChange(rows);
    });
    expect(JSON.parse(getSettingsConfig()).settings).toEqual({
      timeout: 100,
    });
  });
  it("drops the old key when an extra option is renamed away from a prototype-named key", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@ai-sdk/openai",
      settings: { valueOf: "3", timeout: 100 },
      models: {},
    });
    // Mirrors handleExtraOptionKeyChange: rebuild the row map with the new key.
    const rows: Record<string, string> = {};
    for (const [k, v] of Object.entries(result.current.opencodeExtraOptions)) {
      rows[k === "valueOf" ? "count" : k] = v;
    }
    act(() => {
      result.current.handleOpencodeExtraOptionsChange(rows);
    });
    expect(JSON.parse(getSettingsConfig()).settings).toEqual({
      count: "3",
      timeout: 100,
    });
  });
  it("keeps a renamed extra option's stored value type when only the key changes", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@ai-sdk/openai",
      settings: { name: "123", timeout: 100 },
      models: {},
    });
    // Mirrors handleExtraOptionKeyChange: the row's display text moves to
    // the new key untouched.
    const rows: Record<string, string> = {};
    for (const [k, v] of Object.entries(result.current.opencodeExtraOptions)) {
      rows[k === "name" ? "label" : k] = v;
    }
    act(() => {
      result.current.handleOpencodeExtraOptionsChange(rows);
    });
    const options = JSON.parse(getSettingsConfig()).settings;
    expect(options.label).toBe("123");
    expect(options).not.toHaveProperty("name");
  });
  it("does not mistake a kept key with the same display text for a rename source", () => {
    const { result, getSettingsConfig } = renderOpencodeFormState({
      package: "@ai-sdk/openai",
      settings: { name: "100", timeout: 100 },
      models: {},
    });
    // Rename name -> label while timeout (also displayed as "100") stays.
    const rows: Record<string, string> = {};
    for (const [k, v] of Object.entries(result.current.opencodeExtraOptions)) {
      rows[k === "name" ? "label" : k] = v;
    }
    act(() => {
      result.current.handleOpencodeExtraOptionsChange(rows);
    });
    expect(JSON.parse(getSettingsConfig()).settings).toEqual({
      label: "100",
      timeout: 100,
    });
  });
});
