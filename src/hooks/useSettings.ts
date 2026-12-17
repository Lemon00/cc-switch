import {
  DIRECTORY_APPS,
  sanitizeDir,
  sanitizeDirectoryFields,
  type DirectoryAppId,
  type DirectoryField,
} from "@/config/directoryApps";
import { providersApi, settingsApi } from "@/lib/api";
import { useSaveSettingsMutation, useSettingsQuery } from "@/lib/query";
import { toast } from "@/lib/toast";
import type { Settings } from "@/types";
import { syncCurrentProvidersLiveSafe } from "@/utils/postChangeSync";
import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import {
  useDirectorySettings,
  type ResolvedDirectories,
} from "./useDirectorySettings";
import { useSettingsForm, type SettingsFormState } from "./useSettingsForm";
import { useSettingsMetadata } from "./useSettingsMetadata";
interface SaveResult {
  requiresRestart: boolean;
}
// Several settings surfaces share one QueryClient. A refetch may still show the
// previous revision when the next save starts; retain confirmed patches in flight.
interface SaveQueue {
  tail: Promise<void>;
  confirmed: Partial<Settings>;
}
const saves = new WeakMap<object, SaveQueue>();
function enqueueSave<T>(
  client: object,
  work: (confirmed: Partial<Settings>) => Promise<T>,
) {
  const queue: SaveQueue = saves.get(client) ?? {
    tail: Promise.resolve(),
    confirmed: {},
  };
  saves.set(client, queue);
  const result = queue.tail.then(() => work(queue.confirmed));
  const done = () => {
    if (queue.tail === tail) saves.delete(client);
  };
  const tail = result.then(done, done);
  queue.tail = tail;
  return result;
}
export interface UseSettingsResult {
  settings: SettingsFormState | null;
  isLoading: boolean;
  isSaving: boolean;
  isPortable: boolean;
  appConfigDir?: string;
  /** 已保存的 CC Switch 数据目录（没覆盖时为空），用来判断有没有改动没保存 */
  initialAppConfigDir?: string;
  resolvedDirs: ResolvedDirectories;
  requiresRestart: boolean;
  updateSettings: (updates: Partial<SettingsFormState>) => void;
  updateDirectory: (app: DirectoryAppId, value?: string) => void;
  updateAppConfigDir: (value?: string) => void;
  browseDirectory: (app: DirectoryAppId) => Promise<void>;
  browseAppConfigDir: () => Promise<void>;
  resetDirectory: (app: DirectoryAppId) => Promise<void>;
  resetAppConfigDir: () => Promise<void>;
  saveSettings: (
    overrides?: Partial<SettingsFormState>,
    options?: {
      silent?: boolean;
    },
  ) => Promise<SaveResult | null>;
  autoSaveSettings: (
    updates: Partial<SettingsFormState>,
  ) => Promise<SaveResult | null>;
  resetSettings: () => void;
  acknowledgeRestart: () => void;
}
export type { ResolvedDirectories, SettingsFormState };
/**
 * useSettings - 组合层
 * 负责：
 * - 组合 useSettingsForm、useDirectorySettings、useSettingsMetadata
 * - 保存设置逻辑
 * - 重置设置逻辑
 */
export function useSettings(): UseSettingsResult {
  const { t } = useTranslation();
  const { data } = useSettingsQuery();
  const saveMutation = useSaveSettingsMutation();
  const queryClient = useQueryClient();
  const formCommittedRef = useRef<Partial<Settings>>({});
  useEffect(() => {
    formCommittedRef.current = {};
  }, [data]);
  const persistPatch = useCallback(
    async (
      patch: Partial<Settings>,
      confirmed: Partial<Settings>,
      options?: { onAutoLaunchError?: (error: unknown) => void },
    ) => {
      const previous = {
        ...data,
        ...queryClient.getQueryData<Settings>(["settings"]),
        ...formCommittedRef.current,
        ...confirmed,
      };
      await saveMutation.mutateAsync(patch);
      Object.assign(confirmed, patch);
      if (
        patch.launchOnStartup !== undefined &&
        patch.launchOnStartup !== previous.launchOnStartup
      ) {
        try {
          await settingsApi.setAutoLaunch(patch.launchOnStartup);
        } catch (error) {
          // Keep compensation inside the queue, before a newer toggle can run.
          const rollback = {
            launchOnStartup: previous.launchOnStartup ?? false,
          };
          await saveMutation.mutateAsync(rollback);
          Object.assign(confirmed, rollback);
          if (options?.onAutoLaunchError) {
            options.onAutoLaunchError(error);
          } else {
            throw error;
          }
        }
      }
      return previous;
    },
    [data, queryClient, saveMutation],
  );
  // 1️⃣ 表单状态管理
  const {
    settings,
    isLoading: isFormLoading,
    initialLanguage,
    updateSettings,
    resetSettings: resetForm,
    syncLanguage,
  } = useSettingsForm();
  // 2️⃣ 目录管理
  const {
    appConfigDir,
    resolvedDirs,
    isLoading: isDirectoryLoading,
    initialAppConfigDir,
    commitAppConfigDir,
    updateDirectory,
    updateAppConfigDir,
    browseDirectory,
    browseAppConfigDir,
    resetDirectory,
    resetAppConfigDir,
    resetAllDirectories,
  } = useDirectorySettings({
    settings,
    onUpdateSettings: updateSettings,
  });
  // 3️⃣ 元数据管理
  const {
    isPortable,
    requiresRestart,
    isLoading: isMetadataLoading,
    acknowledgeRestart,
    setRequiresRestart,
  } = useSettingsMetadata();
  // 重置设置
  const resetSettings = useCallback(() => {
    resetForm(data ?? null);
    syncLanguage(initialLanguage);
    resetAllDirectories(
      Object.fromEntries(
        DIRECTORY_APPS.map(({ app, field }) => [
          app,
          sanitizeDir(data?.[field]),
        ]),
      ),
    );
    setRequiresRestart(false);
  }, [
    data,
    initialLanguage,
    resetForm,
    syncLanguage,
    resetAllDirectories,
    setRequiresRestart,
  ]);
  // 同步 Claude 插件集成配置到 ~/.claude/settings.json
  // 返回 true 表示已执行过 syncCurrentProvidersLiveSafe，调用方可跳过重复同步
  // prevEnabled 必须由调用方在 saveMutation 之前从实时缓存（queryClient.getQueryData）捕获，
  // 避免 useCallback closure 中 data 因未 re-render 而滞后导致的快速连切 race。
  const syncClaudePluginIfChanged = useCallback(
    async (
      enabled: boolean | undefined,
      prevEnabled: boolean | undefined,
    ): Promise<boolean> => {
      if (enabled === undefined || enabled === prevEnabled) return false;
      try {
        if (enabled) {
          const currentId = await providersApi.getCurrent("claude");
          let isOfficial = false;
          if (currentId) {
            const allProviders = await providersApi.getAll("claude");
            isOfficial = allProviders[currentId]?.category === "official";
          }
          await settingsApi.applyClaudePluginConfig({ official: isOfficial });
        } else {
          await settingsApi.applyClaudePluginConfig({ official: true });
        }
        const syncResult = await syncCurrentProvidersLiveSafe();
        if (!syncResult.ok) {
          console.warn(
            "[useSettings] Failed to sync providers after toggling Claude plugin",
            syncResult.error,
          );
          toast.error(
            t("notifications.syncClaudePluginFailed", {
              defaultValue: "同步 Claude 插件失败",
            }),
          );
        }
        return true;
      } catch (error) {
        console.warn(
          "[useSettings] Failed to sync Claude plugin config",
          error,
        );
        toast.error(
          t("notifications.syncClaudePluginFailed", {
            defaultValue: "同步 Claude 插件失败",
          }),
        );
        return false;
      }
    },
    [t],
  );
  // 即时保存设置（用于 General 标签页的实时更新）
  // 保存基础配置 + 独立的系统 API 调用（开机自启）
  const autoSaveSettings = useCallback(
    async (updates: Partial<SettingsFormState>): Promise<SaveResult | null> => {
      if (!settings) return null;
      return enqueueSave(queryClient, async (confirmed) => {
        try {
          const {
            webdavSync: _ignoredWebdavSync,
            s3Sync: _ignoredS3Sync,
            ...restSettings
          } = updates;
          const payload: Partial<Settings> = {
            ...restSettings,
          };
          for (const { field } of DIRECTORY_APPS) {
            delete payload[field];
          }
          const previous = await persistPatch(payload, confirmed);
          // Claude Code 初次安装确认：开=写入 hasCompletedOnboarding=true；关=删除该字段
          // 仅在本次更新包含 skipClaudeOnboarding 时触发，避免其它自动保存误触发
          const nextSkipClaudeOnboarding = updates.skipClaudeOnboarding;
          if (
            nextSkipClaudeOnboarding !== undefined &&
            nextSkipClaudeOnboarding !==
              (previous.skipClaudeOnboarding ?? false)
          ) {
            try {
              if (nextSkipClaudeOnboarding) {
                await settingsApi.applyClaudeOnboardingSkip();
              } else {
                await settingsApi.clearClaudeOnboardingSkip();
              }
            } catch (error) {
              console.warn(
                "[useSettings] Failed to sync Claude onboarding skip",
                error,
              );
              toast.error(
                nextSkipClaudeOnboarding
                  ? t("notifications.skipClaudeOnboardingFailed", {
                      defaultValue: "跳过 Claude Code 初次安装确认失败",
                    })
                  : t("notifications.clearClaudeOnboardingSkipFailed", {
                      defaultValue: "恢复 Claude Code 初次安装确认失败",
                    }),
              );
            }
          }
          await syncClaudePluginIfChanged(
            payload.enableClaudePluginIntegration,
            previous.enableClaudePluginIntegration,
          );
          // 持久化语言偏好
          try {
            if (typeof window !== "undefined" && updates.language) {
              window.localStorage.setItem("language", updates.language);
            }
          } catch (error) {
            console.warn(
              "[useSettings] Failed to persist language preference",
              error,
            );
          }
          // 更新托盘菜单
          try {
            await providersApi.updateTrayMenu();
          } catch (error) {
            console.warn("[useSettings] Failed to refresh tray menu", error);
          }
          return { requiresRestart: false };
        } catch (error) {
          console.error("[useSettings] Failed to auto-save settings", error);
          toast.error(
            t("notifications.settingsSaveFailed", {
              defaultValue: "保存设置失败: {{error}}",
              error: (error as Error)?.message ?? String(error),
            }),
          );
          throw error;
        }
      });
    },
    [persistPatch, queryClient, settings, syncClaudePluginIfChanged, t],
  );
  // 完整保存设置（用于 Advanced 标签页的手动保存）
  // 包含所有系统 API 调用和完整的验证流程
  const saveSettings = useCallback(
    async (
      overrides?: Partial<SettingsFormState>,
      options?: {
        silent?: boolean;
      },
    ): Promise<SaveResult | null> => {
      const mergedSettings = settings ? { ...settings, ...overrides } : null;
      if (!mergedSettings) return null;
      return enqueueSave(queryClient, async (confirmed) => {
        try {
          const sanitizedAppDir = sanitizeDir(appConfigDir);
          const previousAppDir = initialAppConfigDir;
          const {
            webdavSync: _ignoredWebdavSync,
            s3Sync: _ignoredS3Sync,
            ...restSettings
          } = mergedSettings;
          const payload: Settings = {
            ...restSettings,
            ...sanitizeDirectoryFields(mergedSettings),
            language: mergedSettings.language,
          };
          // Diff the form against the revision it was rendered from plus fields
          // already committed by saveSettings while a refetch is still pending.
          // Explicit overrides are always included; persistPatch merges them
          // with queue-confirmed data.
          const previousSettings = {
            ...data,
            ...sanitizeDirectoryFields(data),
            ...formCommittedRef.current,
          };
          const patch: Partial<Settings> = Object.fromEntries(
            Object.entries(payload).filter(
              ([key, value]) =>
                Object.prototype.hasOwnProperty.call(overrides ?? {}, key) ||
                JSON.stringify(value) !==
                  JSON.stringify(previousSettings[key as keyof Settings]),
            ),
          );
          let autoLaunchError: unknown;
          const previous = await persistPatch(patch, confirmed, {
            onAutoLaunchError: (error) => {
              autoLaunchError = error;
              toast.error(
                t("notifications.settingsSaveFailed", {
                  defaultValue: "保存设置失败: {{error}}",
                  error: (error as Error)?.message ?? String(error),
                }),
              );
            },
          });
          Object.assign(formCommittedRef.current, patch);
          if (autoLaunchError) {
            formCommittedRef.current.launchOnStartup =
              previous.launchOnStartup ?? false;
          }
          const appDirChanged =
            sanitizedAppDir !== (previousAppDir ?? undefined);
          if (appDirChanged) {
            await settingsApi.setAppConfigDirOverride(sanitizedAppDir ?? null);
            commitAppConfigDir(sanitizedAppDir);
          }
          // Claude Code 初次安装确认：开=写入 hasCompletedOnboarding=true；关=删除该字段
          const prevSkipClaudeOnboarding =
            previous.skipClaudeOnboarding ?? false;
          const nextSkipClaudeOnboarding = patch.skipClaudeOnboarding;
          if (
            nextSkipClaudeOnboarding !== undefined &&
            nextSkipClaudeOnboarding !== prevSkipClaudeOnboarding
          ) {
            try {
              if (nextSkipClaudeOnboarding) {
                await settingsApi.applyClaudeOnboardingSkip();
              } else {
                await settingsApi.clearClaudeOnboardingSkip();
              }
            } catch (error) {
              console.warn(
                "[useSettings] Failed to sync Claude onboarding skip",
                error,
              );
              toast.error(
                nextSkipClaudeOnboarding
                  ? t("notifications.skipClaudeOnboardingFailed", {
                      defaultValue: "跳过 Claude Code 初次安装确认失败",
                    })
                  : t("notifications.clearClaudeOnboardingSkipFailed", {
                      defaultValue: "恢复 Claude Code 初次安装确认失败",
                    }),
              );
            }
          }
          const pluginSynced = await syncClaudePluginIfChanged(
            patch.enableClaudePluginIntegration,
            previous.enableClaudePluginIntegration,
          );
          try {
            if (typeof window !== "undefined" && payload.language) {
              window.localStorage.setItem("language", payload.language);
            }
          } catch (error) {
            console.warn(
              "[useSettings] Failed to persist language preference",
              error,
            );
          }
          try {
            await providersApi.updateTrayMenu();
          } catch (error) {
            console.warn("[useSettings] Failed to refresh tray menu", error);
          }
          // 任一 app 的目录覆盖发生变化后，立即把当前状态投影到新的 live 目录。
          // 如果插件同步已经执行过 syncCurrentProvidersLiveSafe，则跳过避免重复
          const previousDirs = sanitizeDirectoryFields(previous);
          const dirChanged = (field: DirectoryField) =>
            payload[field] !== previousDirs[field];
          if (
            !pluginSynced &&
            DIRECTORY_APPS.some(
              ({ field, syncsLive }) => syncsLive && dirChanged(field),
            )
          ) {
            const syncResult = await syncCurrentProvidersLiveSafe();
            if (!syncResult.ok) {
              console.warn(
                "[useSettings] Failed to sync current providers after directory change",
                syncResult.error,
              );
            }
          }
          setRequiresRestart(appDirChanged);
          if (!options?.silent && !autoLaunchError) {
            toast.success(
              t("notifications.settingsSaved", {
                defaultValue: "设置已保存",
              }),
              { closeButton: true },
            );
          }
          return { requiresRestart: appDirChanged };
        } catch (error) {
          console.error("[useSettings] Failed to save settings", error);
          toast.error(
            t("notifications.settingsSaveFailed", {
              defaultValue: "保存设置失败: {{error}}",
              error: (error as Error)?.message ?? String(error),
            }),
          );
          throw error;
        }
      });
    },
    [
      appConfigDir,
      commitAppConfigDir,
      data,
      initialAppConfigDir,
      queryClient,
      persistPatch,
      settings,
      setRequiresRestart,
      syncClaudePluginIfChanged,
      t,
    ],
  );
  const isLoading = useMemo(
    () => isFormLoading || isDirectoryLoading || isMetadataLoading,
    [isFormLoading, isDirectoryLoading, isMetadataLoading],
  );
  return {
    settings,
    isLoading,
    isSaving: saveMutation.isPending,
    isPortable,
    appConfigDir,
    initialAppConfigDir,
    resolvedDirs,
    requiresRestart,
    updateSettings,
    updateDirectory,
    updateAppConfigDir,
    browseDirectory,
    browseAppConfigDir,
    resetDirectory,
    resetAppConfigDir,
    saveSettings,
    autoSaveSettings,
    resetSettings,
    acknowledgeRestart,
  };
}
