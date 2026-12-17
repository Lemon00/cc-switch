import { renderHook, act } from "@testing-library/react";
import { describe, it, expect, beforeEach, vi } from "vitest";
import { useSettings } from "@/hooks/useSettings";
import { settingsApi } from "@/lib/api";
import type { Settings } from "@/types";
const mutateAsyncMock = vi.fn();
const useSettingsQueryMock = vi.fn();
const setAppConfigDirOverrideMock = vi.fn();
const applyClaudePluginConfigMock = vi.fn();
const applyClaudeOnboardingSkipMock = vi.fn();
const clearClaudeOnboardingSkipMock = vi.fn();
const syncCurrentProvidersLiveMock = vi.fn();
const updateTrayMenuMock = vi.fn();
const getCurrentMock = vi.fn();
const getAllMock = vi.fn();
const getQueryDataMock = vi.fn();
const toastErrorMock = vi.fn();
const toastSuccessMock = vi.fn();
let settingsFormMock: any;
let directorySettingsMock: any;
let metadataMock: any;
let serverSettings: Settings;
let queryClientMock: {
  getQueryData: (...args: unknown[]) => unknown;
  invalidateQueries: () => Promise<void>;
};
vi.mock("sonner", () => ({
  toast: {
    error: (...args: unknown[]) => toastErrorMock(...args),
    success: (...args: unknown[]) => toastSuccessMock(...args),
  },
}));
vi.mock("@/hooks/useSettingsForm", () => ({
  useSettingsForm: () => settingsFormMock,
}));
vi.mock("@/hooks/useDirectorySettings", () => ({
  useDirectorySettings: () => directorySettingsMock,
}));
vi.mock("@/hooks/useSettingsMetadata", () => ({
  useSettingsMetadata: () => metadataMock,
}));
vi.mock("@/lib/query", () => ({
  useSettingsQuery: (...args: unknown[]) => useSettingsQueryMock(...args),
  useSaveSettingsMutation: () => ({
    mutateAsync: mutateAsyncMock,
    isPending: false,
  }),
}));
vi.mock("@tanstack/react-query", async () => {
  const actual = await vi.importActual<typeof import("@tanstack/react-query")>(
    "@tanstack/react-query",
  );
  return {
    ...actual,
    useQueryClient: () => queryClientMock,
  };
});
vi.mock("@/lib/api", () => ({
  settingsApi: {
    setAutoLaunch: vi.fn().mockResolvedValue(undefined),
    setAppConfigDirOverride: (...args: unknown[]) =>
      setAppConfigDirOverrideMock(...args),
    applyClaudePluginConfig: (...args: unknown[]) =>
      applyClaudePluginConfigMock(...args),
    applyClaudeOnboardingSkip: (...args: unknown[]) =>
      applyClaudeOnboardingSkipMock(...args),
    clearClaudeOnboardingSkip: (...args: unknown[]) =>
      clearClaudeOnboardingSkipMock(...args),
    syncCurrentProvidersLive: (...args: unknown[]) =>
      syncCurrentProvidersLiveMock(...args),
  },
  providersApi: {
    updateTrayMenu: (...args: unknown[]) => updateTrayMenuMock(...args),
    getCurrent: (...args: unknown[]) => getCurrentMock(...args),
    getAll: (...args: unknown[]) => getAllMock(...args),
  },
}));
const createSettingsFormMock = (overrides: Record<string, unknown> = {}) => ({
  settings: {
    showInTray: true,
    minimizeToTrayOnClose: true,
    enableClaudePluginIntegration: false,
    skipClaudeOnboarding: true,
    claudeConfigDir: "/claude",
    codexConfigDir: "/codex",
    opencodeConfigDir: "/opencode",
    language: "zh",
  },
  isLoading: false,
  initialLanguage: "zh",
  updateSettings: vi.fn(),
  resetSettings: vi.fn(),
  syncLanguage: vi.fn(),
  ...overrides,
});
const createDirectorySettingsMock = (
  overrides: Record<string, unknown> = {},
) => ({
  appConfigDir: undefined,
  resolvedDirs: {
    appConfig: "/home/mock/.cc-switch",
    claude: "/default/claude",
    codex: "/default/codex",
    opencode: "/default/opencode",
  },
  isLoading: false,
  initialAppConfigDir: undefined,
  commitAppConfigDir: vi.fn(),
  updateDirectory: vi.fn(),
  updateAppConfigDir: vi.fn(),
  browseDirectory: vi.fn(),
  browseAppConfigDir: vi.fn(),
  resetDirectory: vi.fn(),
  resetAppConfigDir: vi.fn(),
  resetAllDirectories: vi.fn(),
  ...overrides,
});
const createMetadataMock = (overrides: Record<string, unknown> = {}) => ({
  isPortable: false,
  requiresRestart: false,
  isLoading: false,
  acknowledgeRestart: vi.fn(),
  setRequiresRestart: vi.fn(),
  ...overrides,
});
describe("useSettings hook", () => {
  it("continues directory synchronization when OS auto-launch sync fails", async () => {
    vi.mocked(settingsApi.setAutoLaunch).mockRejectedValueOnce(
      Error("OS denied"),
    );
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        launchOnStartup: true,
        codexConfigDir: "/new/codex",
      },
    });
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });
    expect(syncCurrentProvidersLiveMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock).toHaveBeenCalled();
  });

  it("rolls back only auto-launch before a queued manual retry", async () => {
    serverSettings.launchOnStartup = false;
    const disk = { ...serverSettings };
    mutateAsyncMock.mockImplementation(async (patch) =>
      Object.assign(disk, patch),
    );
    vi.mocked(settingsApi.setAutoLaunch)
      .mockRejectedValueOnce(Error("OS denied"))
      .mockResolvedValueOnce(true);
    const { result } = renderHook(() => useSettings());
    const failed = result.current.autoSaveSettings({
      launchOnStartup: true,
      showInTray: false,
    });
    const retry = result.current.saveSettings({ launchOnStartup: true });
    await expect(failed).rejects.toThrow("OS denied");
    await retry;
    expect(mutateAsyncMock.mock.calls[1][0]).toEqual({
      launchOnStartup: false,
    });
    expect(settingsApi.setAutoLaunch).toHaveBeenCalledTimes(2);
    expect(disk.launchOnStartup).toBe(true);
    expect(disk.showInTray).toBe(false);
  });
  it.each([true, false])(
    "serializes a reverse toggle when the first write succeeds: %s",
    async (success) => {
      serverSettings.launchOnStartup = false;
      serverSettings.skipClaudeOnboarding = false;
      let release!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      const disk = { ...serverSettings };
      const system: boolean[] = [];
      vi.mocked(settingsApi.setAutoLaunch).mockImplementation(async (value) => {
        system.push(value);
        return true;
      });
      mutateAsyncMock
        .mockImplementationOnce(async (patch) => {
          await gate;
          if (!success) throw Error("save failed");
          Object.assign(disk, patch);
        })
        .mockImplementation(async (patch) => Object.assign(disk, patch));
      const { result } = renderHook(() => useSettings());
      const toggle = (enabled: boolean) =>
        result.current.autoSaveSettings({
          launchOnStartup: enabled,
          skipClaudeOnboarding: enabled,
        });
      const one = toggle(true).catch(() => null);
      const two = toggle(false);
      await Promise.resolve();
      expect(mutateAsyncMock).toHaveBeenCalledTimes(1);
      release();
      await Promise.all([one, two]);
      expect(system).toEqual(success ? [true, false] : []);
      expect(disk.launchOnStartup).toBe(false);
      expect(disk.skipClaudeOnboarding).toBe(false);
      expect(clearClaudeOnboardingSkipMock).toHaveBeenCalledTimes(
        success ? 1 : 0,
      );
    },
  );

  it("saves reverting the same field before query data refetches", async () => {
    const disk = { ...serverSettings };
    mutateAsyncMock.mockImplementation(async (patch) => {
      Object.assign(disk, patch);
      return true;
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        codexConfigDir: "/new/codex",
      },
    });
    const { result, rerender } = renderHook(() => useSettings());

    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });
    expect(mutateAsyncMock).toHaveBeenNthCalledWith(1, {
      codexConfigDir: "/new/codex",
    });
    expect(disk.codexConfigDir).toBe("/new/codex");

    // Simulate reverting the form field before useSettingsQuery delivers a refetched `data`.
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        codexConfigDir: "/server/codex",
      },
    });
    rerender();

    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });
    expect(mutateAsyncMock).toHaveBeenNthCalledWith(2, {
      codexConfigDir: "/server/codex",
    });
    expect(disk.codexConfigDir).toBe("/server/codex");
    expect(syncCurrentProvidersLiveMock).toHaveBeenCalledTimes(2);
  });
  beforeEach(() => {
    vi.mocked(settingsApi.setAutoLaunch).mockReset().mockResolvedValue(true);
    mutateAsyncMock.mockReset();
    useSettingsQueryMock.mockReset();
    setAppConfigDirOverrideMock.mockReset();
    applyClaudePluginConfigMock.mockReset();
    applyClaudeOnboardingSkipMock.mockReset();
    clearClaudeOnboardingSkipMock.mockReset();
    syncCurrentProvidersLiveMock.mockReset();
    getCurrentMock.mockReset();
    getAllMock.mockReset();
    getQueryDataMock.mockReset();
    queryClientMock = {
      getQueryData: (...args: unknown[]) => getQueryDataMock(...args),
      invalidateQueries: async () => {},
    };
    toastErrorMock.mockReset();
    toastSuccessMock.mockReset();
    window.localStorage.clear();
    serverSettings = {
      showInTray: true,
      minimizeToTrayOnClose: true,
      enableClaudePluginIntegration: false,
      skipClaudeOnboarding: true,
      claudeConfigDir: "/server/claude",
      codexConfigDir: "/server/codex",
      opencodeConfigDir: "/server/opencode",
      language: "zh",
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
      },
    });
    directorySettingsMock = createDirectorySettingsMock();
    metadataMock = createMetadataMock();
    mutateAsyncMock.mockResolvedValue(true);
    setAppConfigDirOverrideMock.mockResolvedValue(true);
    applyClaudePluginConfigMock.mockResolvedValue(true);
    applyClaudeOnboardingSkipMock.mockResolvedValue(true);
    clearClaudeOnboardingSkipMock.mockResolvedValue(true);
    syncCurrentProvidersLiveMock.mockResolvedValue({ ok: true });
    getCurrentMock.mockResolvedValue(null);
    getAllMock.mockResolvedValue({});
    // 默认将 queryClient 缓存对齐到 serverSettings，既有断言的 "prev === data" 语义保持不变
    getQueryDataMock.mockImplementation(() => serverSettings);
  });
  it.each(["en", "zh"] as const)(
    "persists %s through settings auto-save and startup cache",
    async (language) => {
      const { result } = renderHook(() => useSettings());
      await act(async () => {
        expect(await result.current.autoSaveSettings({ language })).toEqual({
          requiresRestart: false,
        });
      });
      expect(mutateAsyncMock).toHaveBeenCalledWith({ language });
      expect(window.localStorage.getItem("language")).toBe(language);
    },
  );
  it("concurrent auto-saves submit disjoint patches, not stale forms", async () => {
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await Promise.all([
        result.current.autoSaveSettings({ showInTray: false }),
        result.current.autoSaveSettings({ silentStartup: true }),
      ]);
    });
    expect(mutateAsyncMock.mock.calls.map(([payload]) => payload)).toEqual([
      { showInTray: false },
      { silentStartup: true },
    ]);
  });
  it("manual saves preserve unrelated settings that changed after the form loaded", async () => {
    getQueryDataMock.mockImplementation(() => ({
      ...serverSettings,
      showInTray: false,
    }));
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await result.current.saveSettings(
        { codexConfigDir: undefined },
        { silent: true },
      );
    });
    const patch = mutateAsyncMock.mock.calls[0][0];
    expect(patch).not.toHaveProperty("showInTray");
    expect(patch).toHaveProperty("codexConfigDir", undefined);
  });
  it("auto-saves and applies Claude onboarding skip when toggled on", async () => {
    serverSettings = {
      ...serverSettings,
      skipClaudeOnboarding: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
        skipClaudeOnboarding: false,
      },
    });
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await result.current.autoSaveSettings({ skipClaudeOnboarding: true });
    });
    expect(applyClaudeOnboardingSkipMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock).not.toHaveBeenCalled();
  });
  it("auto-saves and clears Claude onboarding skip when toggled off", async () => {
    serverSettings = {
      ...serverSettings,
      skipClaudeOnboarding: true,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
        skipClaudeOnboarding: true,
      },
    });
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await result.current.autoSaveSettings({ skipClaudeOnboarding: false });
    });
    expect(clearClaudeOnboardingSkipMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock).not.toHaveBeenCalled();
  });
  it("saves settings and flags restart when app config directory changes", async () => {
    serverSettings = {
      ...serverSettings,
      enableClaudePluginIntegration: false,
      claudeConfigDir: "/server/claude",
      codexConfigDir: undefined,
      opencodeConfigDir: "/server/opencode",
      language: "zh",
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        claudeConfigDir: "  /custom/claude  ",
        codexConfigDir: "   ",
        language: "zh",
        enableClaudePluginIntegration: true, // 状态从 false 变为 true
      },
      initialLanguage: "zh",
    });
    directorySettingsMock = createDirectorySettingsMock({
      appConfigDir: "  /override/app  ",
      initialAppConfigDir: "/previous/app",
    });
    const { result } = renderHook(() => useSettings());
    let saveResult: {
      requiresRestart: boolean;
    } | null = null;
    await act(async () => {
      saveResult = await result.current.saveSettings();
    });
    expect(saveResult).toEqual({ requiresRestart: true });
    // 存完把基准值换成刚存的，保存按钮和下一次「需要重启」只跟新改动走
    expect(directorySettingsMock.commitAppConfigDir).toHaveBeenCalledWith(
      "/override/app",
    );
    expect(mutateAsyncMock).toHaveBeenCalledTimes(1);
    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload.claudeConfigDir).toBe("/custom/claude");
    expect(payload.codexConfigDir).toBeUndefined();
    expect(payload).not.toHaveProperty("opencodeConfigDir");
    expect(payload).not.toHaveProperty("language");
    expect(payload).not.toHaveProperty("showInTray");
    expect(setAppConfigDirOverrideMock).toHaveBeenCalledWith("/override/app");
    // 状态改变，应该调用 API
    expect(applyClaudePluginConfigMock).toHaveBeenCalledWith({
      official: false,
    });
    expect(metadataMock.setRequiresRestart).toHaveBeenCalledWith(true);
    expect(window.localStorage.getItem("language")).toBe("zh");
    expect(toastErrorMock).not.toHaveBeenCalled();
    // 插件同步已包含 syncCurrentProvidersLiveSafe，目录变更不再重复调用
    expect(syncCurrentProvidersLiveMock).toHaveBeenCalledTimes(1);
  });
  it("saves settings without restart when directory unchanged", async () => {
    // 确保服务器和本地状态一致，不触发 API 调用
    serverSettings = {
      ...serverSettings,
      enableClaudePluginIntegration: false,
      launchOnStartup: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        enableClaudePluginIntegration: false, // 状态未变
        launchOnStartup: false, // 状态未变
        language: "zh",
      },
      initialLanguage: "zh",
    });
    directorySettingsMock = createDirectorySettingsMock({
      appConfigDir: undefined,
      initialAppConfigDir: undefined,
    });
    const { result } = renderHook(() => useSettings());
    let saveResult: {
      requiresRestart: boolean;
    } | null = null;
    await act(async () => {
      saveResult = await result.current.saveSettings();
    });
    expect(saveResult).toEqual({ requiresRestart: false });
    expect(setAppConfigDirOverrideMock).not.toHaveBeenCalled();
    // 状态未改变，不应调用 API
    expect(applyClaudePluginConfigMock).not.toHaveBeenCalled();
    expect(metadataMock.setRequiresRestart).toHaveBeenCalledWith(false);
    // 目录未变化，不应触发同步
    expect(syncCurrentProvidersLiveMock).not.toHaveBeenCalled();
  });
  it.each([
    ["claudeConfigDir", 1],
    ["codexConfigDir", 1],
    ["opencodeConfigDir", 1],
  ] as const)(
    "saves a changed %s and projects providers %i time(s)",
    async (field, syncCalls) => {
      settingsFormMock = createSettingsFormMock({
        settings: { ...serverSettings, [field]: "  /custom/dir  " },
      });
      const { result } = renderHook(() => useSettings());
      await act(async () => {
        await result.current.saveSettings(undefined, { silent: true });
      });
      const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
      expect(payload[field]).toBe("/custom/dir");
      expect(syncCurrentProvidersLiveMock).toHaveBeenCalledTimes(syncCalls);
    },
  );
  it("clears an OpenCode directory override and projects providers", async () => {
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        opencodeConfigDir: "   ",
      },
    });
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await result.current.saveSettings(undefined, { silent: true });
    });
    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload.opencodeConfigDir).toBeUndefined();
    expect(payload).toHaveProperty("opencodeConfigDir");
    expect(syncCurrentProvidersLiveMock).toHaveBeenCalledTimes(1);
  });
  it("auto-saves the persisted directory, not an unsaved draft", async () => {
    // Directory rows only commit on the explicit Save button. An unrelated
    // auto-save (a General tab toggle) must not smuggle the half-typed path in.
    serverSettings = {
      ...serverSettings,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
      },
    });
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await result.current.autoSaveSettings({ launchOnStartup: true });
    });
    const payload = mutateAsyncMock.mock.calls[0][0] as Settings;
    expect(payload).not.toHaveProperty("ompConfigDir");
    expect(payload).not.toHaveProperty("opencodeConfigDir");
  });
  it("shows toast when Claude plugin sync fails but continues flow", async () => {
    // 设置服务器状态为 false,本地状态为 true,触发状态变化
    serverSettings = {
      ...serverSettings,
      enableClaudePluginIntegration: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        enableClaudePluginIntegration: true, // 状态改变
        language: "zh",
      },
    });
    directorySettingsMock = createDirectorySettingsMock({
      appConfigDir: "/override/app",
      initialAppConfigDir: "/prior/app",
    });
    applyClaudePluginConfigMock.mockRejectedValueOnce(new Error("sync failed"));
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await result.current.saveSettings();
    });
    expect(toastErrorMock).toHaveBeenCalled();
    const message = toastErrorMock.mock.calls.at(-1)?.[0] as string;
    expect(message).toContain("同步 Claude 插件失败");
    expect(metadataMock.setRequiresRestart).toHaveBeenCalledWith(true);
  });
  it("detects explicit plugin toggle via live cache even when closure data is stale", async () => {
    // 模拟快速连切后的 race：useSettingsQueryMock 的 data 滞后停留在 false（closure 未更新），
    // 但 queryClient 缓存（getQueryData）实时值已为 true（上次持久化到 enabled），
    // form 里用户想切回 false。旧实现会因 data === form 而跳过副作用；新实现应读 prev=true 并执行。
    serverSettings = {
      ...serverSettings,
      enableClaudePluginIntegration: false,
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        enableClaudePluginIntegration: false,
        language: "zh",
      },
    });
    directorySettingsMock = createDirectorySettingsMock();
    // 缓存里的"真实上次值"是 true（enabled），与 closure data(false) 有时序差
    getQueryDataMock.mockImplementation(() => ({
      ...serverSettings,
      enableClaudePluginIntegration: true,
    }));
    const { result } = renderHook(() => useSettings());
    await act(async () => {
      await result.current.saveSettings(
        { enableClaudePluginIntegration: false },
        { silent: true },
      );
    });
    expect(applyClaudePluginConfigMock).toHaveBeenCalledWith({
      official: true,
    });
    expect(syncCurrentProvidersLiveMock).toHaveBeenCalled();
  });
  it("resets form, language and directories using server data", () => {
    serverSettings = {
      ...serverSettings,
      claudeConfigDir: "  /server/claude  ",
      codexConfigDir: "   ",
      language: "zh",
    };
    useSettingsQueryMock.mockReturnValue({
      data: serverSettings,
      isLoading: false,
    });
    settingsFormMock = createSettingsFormMock({
      settings: {
        ...serverSettings,
        language: "zh",
      },
      initialLanguage: "zh",
    });
    directorySettingsMock = createDirectorySettingsMock();
    const { result } = renderHook(() => useSettings());
    act(() => {
      result.current.resetSettings();
    });
    expect(settingsFormMock.resetSettings).toHaveBeenCalledWith(serverSettings);
    expect(settingsFormMock.syncLanguage).toHaveBeenCalledWith(
      settingsFormMock.initialLanguage,
    );
    expect(directorySettingsMock.resetAllDirectories).toHaveBeenCalledWith({
      claude: "/server/claude",
      codex: undefined,
      opencode: "/server/opencode",
    });
    expect(metadataMock.setRequiresRestart).toHaveBeenCalledWith(false);
  });
  it("returns null immediately when settings state is missing", async () => {
    settingsFormMock = createSettingsFormMock({
      settings: null,
    });
    const { result } = renderHook(() => useSettings());
    let resultValue: {
      requiresRestart: boolean;
    } | null = null;
    await act(async () => {
      resultValue = await result.current.saveSettings();
    });
    expect(resultValue).toBeNull();
    expect(mutateAsyncMock).not.toHaveBeenCalled();
    expect(setAppConfigDirOverrideMock).not.toHaveBeenCalled();
  });
  it("throws when save mutation rejects and keeps restart flag untouched", async () => {
    settingsFormMock = createSettingsFormMock();
    directorySettingsMock = createDirectorySettingsMock({
      appConfigDir: "/override/app",
      initialAppConfigDir: "/override/app",
    });
    const rejection = new Error("save failed");
    mutateAsyncMock.mockRejectedValueOnce(rejection);
    const { result } = renderHook(() => useSettings());
    await expect(
      act(async () => {
        await result.current.saveSettings();
      }),
    ).rejects.toThrow("save failed");
    expect(setAppConfigDirOverrideMock).not.toHaveBeenCalled();
    expect(metadataMock.setRequiresRestart).not.toHaveBeenCalledWith(true);
  });
});
