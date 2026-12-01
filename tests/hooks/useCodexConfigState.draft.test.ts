import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useCodexConfigState } from "@/components/providers/forms/hooks/useCodexConfigState";

const config =
  'model = "first"\nmodel_provider = "custom"\n# user-owned comment\n[model_providers.custom]\nbase_url = "https://first.example/v1"\nwire_api = "responses"\n';
const initialData = {
  settingsConfig: {
    auth: { OPENAI_API_KEY: "first-key", tokens: { account_id: "keep" } },
    config,
  },
};

describe("Codex draft ownership", () => {
  it("exposes raw-editor changes in the same committed render", () => {
    const seen: string[] = [];
    const { result } = renderHook(() => {
      const state = useCodexConfigState({ initialData });
      seen.push(state.codexModel);
      return state;
    });
    seen.length = 0;
    act(() =>
      result.current.handleCodexConfigChange(
        config.replace('"first"', '"second"'),
      ),
    );
    expect(seen).toEqual(["second"]);
    expect(result.current.codexBaseUrl).toBe("https://first.example/v1");
  });

  it("applies a field update to the latest queued raw draft", () => {
    const { result } = renderHook(() => useCodexConfigState({ initialData }));
    act(() => {
      result.current.setCodexConfig(
        config.replace('"first"', '"second"') + "custom_setting = true\n",
      );
      result.current.handleCodexBaseUrlChange("https://second.example/v1");
    });
    expect(result.current.codexModel).toBe("second");
    expect(result.current.codexConfig).toContain("custom_setting = true");
    expect(result.current.codexConfig).toContain("# user-owned comment");
    expect(result.current.codexBaseUrl).toBe("https://second.example/v1");
  });

  it("does not overwrite auth edits queued before a key change", () => {
    const { result } = renderHook(() => useCodexConfigState({ initialData }));
    act(() => {
      result.current.setCodexAuth(
        '{"tokens":{"account_id":"new-account"},"custom":42}',
      );
      result.current.handleCodexApiKeyChange(" second-key ");
    });
    expect(JSON.parse(result.current.codexAuth)).toEqual({
      tokens: { account_id: "new-account" },
      custom: 42,
      OPENAI_API_KEY: "second-key",
    });
    expect(result.current.codexApiKey).toBe("second-key");
  });

  it("retains invalid raw auth and its error while a key field is edited", () => {
    const { result } = renderHook(() => useCodexConfigState({ initialData }));
    act(() => {
      result.current.setCodexAuth('{"unfinished":');
      result.current.handleCodexApiKeyChange("temporary-key");
    });
    expect(result.current.codexAuth).toBe('{"unfinished":');
    expect(result.current.codexAuthError).toBe("Invalid JSON format");
    expect(result.current.codexApiKey).toBe("temporary-key");
    act(() => result.current.setCodexAuth('{"OPENAI_API_KEY":"fixed"}'));
    expect(result.current.codexApiKey).toBe("fixed");
    expect(result.current.codexAuthError).toBe("");
  });

  it("clears both credential locations without resurrecting a bearer fallback", () => {
    const { result } = renderHook(() => useCodexConfigState({ initialData }));
    act(() =>
      result.current.setCodexConfig(
        'experimental_bearer_token = "old-token"\n' + config,
      ),
    );
    act(() => result.current.handleCodexApiKeyChange(""));
    expect(result.current.codexApiKey).toBe("");
    expect(result.current.codexConfig).not.toContain("old-token");
    expect(JSON.parse(result.current.codexAuth).tokens).toEqual({
      account_id: "keep",
    });
  });

  it("does not schedule synchronization timers for field edits", () => {
    const { result } = renderHook(() => useCodexConfigState({ initialData }));
    const timer = vi.spyOn(globalThis, "setTimeout");
    try {
      act(() => {
        result.current.handleCodexBaseUrlChange("https://next.example/v1");
        result.current.handleCodexModelChange("next");
      });
      expect(timer).not.toHaveBeenCalled();
    } finally {
      timer.mockRestore();
    }
  });

  it("replaces the whole draft when switching providers or presets", () => {
    const { result, rerender } = renderHook(
      ({ initialData }) => useCodexConfigState({ initialData }),
      { initialProps: { initialData } },
    );
    act(() => result.current.setCodexAuth("broken"));
    rerender({
      initialData: {
        settingsConfig: {
          auth: { OPENAI_API_KEY: "new-key", tokens: { account_id: "new" } },
          config: "",
        },
      },
    });
    expect(result.current.codexBaseUrl).toBe("");
    expect(result.current.codexModel).toBe("");
    expect(result.current.codexAuthError).toBe("");
    act(() => result.current.resetCodexConfig({}, config));
    expect(result.current.codexApiKey).toBe("");
    expect(result.current.codexCatalogModels).toEqual([]);
    expect(result.current.codexAutoReviewModel).toBe("");
  });
});
