import { promptsApi, type AppId, type Prompt } from "@/lib/api";
import type {
  PromptMutationReceipt,
  PromptWriteExpectation,
} from "@/lib/api/prompts";
import { APP_IDS } from "@/config/appCapabilities";
import { removeLocalCache } from "@/lib/localCache";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
const EMPTY_PROMPTS: Record<string, Prompt> = {};
interface PromptActionsOptions {
  /** false：成功时不弹通用 toast（提示词页自己写带后果和撤销的 toast）；失败照样提示 */
  notify?: boolean;
}
export function usePromptActions(
  appId: AppId,
  { notify = true }: PromptActionsOptions = {},
) {
  const { t } = useTranslation();
  const [prompts, setPrompts] = useState<Record<string, Prompt>>({});
  const [promptsAppId, setPromptsAppId] = useState<AppId | null>(null);
  const [loading, setLoading] = useState(false);
  const [currentFileContent, setCurrentFileContent] = useState<string | null>(
    null,
  );
  const [currentFileAppId, setCurrentFileAppId] = useState<AppId | null>(null);
  const togglingId = null;
  const reloadGenerationRef = useRef(0);
  const currentAppIdRef = useRef(appId);
  const promptsAppIdRef = useRef<AppId | null>(null);
  // 最近一次从后端读到的列表（写操作之后调用方要拿新列表比对，比如启用时多出来的「原始提示词」）
  const latestLoadedRef = useRef<{
    appId: AppId;
    prompts: Record<string, Prompt>;
  } | null>(null);
  currentAppIdRef.current = appId;
  const visiblePrompts = promptsAppId === appId ? prompts : EMPTY_PROMPTS;
  const visibleCurrentFileContent =
    currentFileAppId === appId ? currentFileContent : null;
  const updatePromptsForApp = useCallback(
    (
      targetAppId: AppId,
      updater: (current: Record<string, Prompt>) => Record<string, Prompt>,
    ) => {
      if (currentAppIdRef.current !== targetAppId) return;
      const previousAppId = promptsAppIdRef.current;
      setPrompts((current) =>
        updater(previousAppId === targetAppId ? current : EMPTY_PROMPTS),
      );
      promptsAppIdRef.current = targetAppId;
      setPromptsAppId(targetAppId);
    },
    [],
  );
  useEffect(
    () => () => {
      reloadGenerationRef.current += 1;
    },
    [],
  );
  useEffect(() => {
    // Retire old, unscoped plaintext copies without reading their contents.
    for (const app of APP_IDS) removeLocalCache(`prompts.${app}.v1`);
  }, []);
  const reload = useCallback(async (): Promise<boolean> => {
    const requestAppId = appId;
    if (currentAppIdRef.current !== requestAppId) return false;
    const requestGeneration = ++reloadGenerationRef.current;
    const isCurrentRequest = () =>
      reloadGenerationRef.current === requestGeneration &&
      currentAppIdRef.current === requestAppId;
    // Keep a mounted page's last complete snapshot on transient file errors.
    // localStorage, in contrast, outlives database replacements and restarts.
    setLoading(promptsAppIdRef.current !== requestAppId);
    try {
      const { prompts: data, fileContent } =
        await promptsApi.getSnapshot(requestAppId);
      if (!isCurrentRequest()) return false;
      latestLoadedRef.current = { appId: requestAppId, prompts: data };
      updatePromptsForApp(requestAppId, () => data);
      setCurrentFileContent(fileContent);
      setCurrentFileAppId(requestAppId);
      return true;
    } catch {
      if (isCurrentRequest()) {
        toast.error(t("prompts.loadFailed"));
      }
      return false;
    } finally {
      if (isCurrentRequest()) {
        setLoading(false);
      }
    }
  }, [appId, t, updatePromptsForApp]);
  const savePrompt = useCallback(
    async (id: string, prompt: Prompt, expected?: PromptWriteExpectation) => {
      try {
        await promptsApi.upsertPrompt(
          appId,
          id,
          prompt,
          expected ?? {
            prompt: visiblePrompts[id] ?? null,
            fileContent: visibleCurrentFileContent,
          },
        );
        updatePromptsForApp(appId, (current) => ({
          ...current,
          [id]: prompt,
        }));
        const refreshed =
          currentAppIdRef.current === appId ? await reload() : false;
        if (notify) {
          toast.success(t("prompts.saveSuccess"), {
            closeButton: true,
            description: undefined,
          });
        }
        return refreshed;
      } catch (error) {
        toast.error(t("prompts.saveFailed"), {
          description: extractErrorMessage(error) || undefined,
        });
        throw error;
      }
    },
    [
      appId,
      notify,
      reload,
      t,
      updatePromptsForApp,
      visiblePrompts,
      visibleCurrentFileContent,
    ],
  );
  const deletePrompt = useCallback(
    async (id: string, expected?: Prompt) => {
      try {
        if (expected) await promptsApi.deletePrompt(appId, id, expected);
        else await promptsApi.deletePrompt(appId, id);
        updatePromptsForApp(appId, (current) => {
          const next = { ...current };
          delete next[id];
          return next;
        });
        const refreshed =
          currentAppIdRef.current === appId ? await reload() : false;
        if (notify) {
          toast.success(t("prompts.deleteSuccess"), { closeButton: true });
        }
        return refreshed;
      } catch (error) {
        toast.error(t("prompts.deleteFailed"));
        throw error;
      }
    },
    [appId, notify, reload, t, updatePromptsForApp],
  );
  const enablePrompt = useCallback(
    async (id: string) => {
      try {
        await promptsApi.enablePrompt(appId, id);
        updatePromptsForApp(appId, (current) =>
          Object.fromEntries(
            Object.entries(current).map(([key, prompt]) => [
              key,
              { ...prompt, enabled: key === id },
            ]),
          ),
        );
        const refreshed =
          currentAppIdRef.current === appId ? await reload() : false;
        if (notify) {
          toast.success(t("prompts.enableSuccess"), { closeButton: true });
        }
        return refreshed;
      } catch (error) {
        toast.error(t("prompts.enableFailed"));
        throw error;
      }
    },
    [appId, notify, reload, t, updatePromptsForApp],
  );
  const toggleEnabled = useCallback(
    async (id: string, enabled: boolean) => {
      const previousPrompts = visiblePrompts;
      const mutationGeneration = reloadGenerationRef.current;
      if (enabled) {
        const updatedPrompts = Object.fromEntries(
          Object.entries(visiblePrompts).map(([key, prompt]) => [
            key,
            { ...prompt, enabled: key === id },
          ]),
        );
        updatePromptsForApp(appId, () => updatedPrompts);
      } else {
        updatePromptsForApp(appId, (current) => ({
          ...current,
          [id]: {
            ...current[id],
            enabled: false,
          },
        }));
      }
      try {
        let receipt: PromptMutationReceipt;
        if (enabled) {
          receipt = await promptsApi.enablePrompt(appId, id);
          if (notify) {
            toast.success(t("prompts.enableSuccess"), { closeButton: true });
          }
        } else {
          receipt = await promptsApi.upsertPrompt(
            appId,
            id,
            {
              ...visiblePrompts[id],
              enabled: false,
            },
            {
              prompt: visiblePrompts[id] ?? null,
              fileContent: visibleCurrentFileContent,
            },
          );
          if (notify) {
            toast.success(t("prompts.disableSuccess"), { closeButton: true });
          }
        }
        const refreshed =
          currentAppIdRef.current === appId ? await reload() : false;
        return { refreshed, receipt };
      } catch (error) {
        if (
          currentAppIdRef.current === appId &&
          reloadGenerationRef.current === mutationGeneration
        ) {
          updatePromptsForApp(appId, () => previousPrompts);
        }
        toast.error(
          enabled ? t("prompts.enableFailed") : t("prompts.disableFailed"),
        );
        throw error;
      }
    },
    [
      appId,
      notify,
      reload,
      t,
      updatePromptsForApp,
      visiblePrompts,
      visibleCurrentFileContent,
    ],
  );
  const importFromFile = useCallback(async () => {
    try {
      const imported = await promptsApi.importRecord(appId);
      if (currentAppIdRef.current === appId) {
        await reload();
      }
      if (notify) {
        toast.success(t("prompts.importSuccess"), { closeButton: true });
      }
      return imported;
    } catch (error) {
      toast.error(t("prompts.importFailed"));
      throw error;
    }
  }, [appId, notify, reload, t]);
  /** 最近一次读到的当前应用列表；还没读过或读的是别的应用时返回 null。 */
  const getLatestPrompts = useCallback((): Record<string, Prompt> | null => {
    const latest = latestLoadedRef.current;
    return latest && latest.appId === currentAppIdRef.current
      ? latest.prompts
      : null;
  }, []);
  return {
    prompts: visiblePrompts,
    loading,
    currentFileContent: visibleCurrentFileContent,
    togglingId,
    reload,
    savePrompt,
    deletePrompt,
    enablePrompt,
    toggleEnabled,
    importFromFile,
    getLatestPrompts,
  };
}
