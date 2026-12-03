import { profilesApi, providersApi } from "@/lib/api";
import type { ProfileScope } from "@/lib/api/profiles";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  invalidateQueriesAfterChange,
  resetQueriesAfterIdentityChange,
} from "./invalidation";
import { claudeLoginQueryKeys } from "./providerCache";
import { proxyKeys } from "./proxy";
import { nativeIdentityQueryKeys } from "./subscriptionKeys";
/** UI 和托盘应用 Profile 共用同一份失效清单。旧事件无 scope 时刷新所有受支持分组。 */
const profileChanges = new WeakMap<QueryClient, Map<string, Promise<void>>>();

export function invalidateProfileCaches(
  queryClient: QueryClient,
  scope?: ProfileScope,
  changeId?: string,
): Promise<void> {
  if (!changeId) return refreshProfileCaches(queryClient, scope);
  let changes = profileChanges.get(queryClient);
  if (!changes) {
    changes = new Map();
    profileChanges.set(queryClient, changes);
  }
  const key = JSON.stringify([scope, changeId]);
  const existing = changes.get(key);
  if (existing) return existing;
  const refresh = refreshProfileCaches(queryClient, scope).catch((error) => {
    changes.delete(key);
    throw error;
  });
  changes.set(key, refresh);
  if (changes.size > 128) changes.delete(changes.keys().next().value!);
  return refresh;
}

async function refreshProfileCaches(
  queryClient: QueryClient,
  scope?: ProfileScope,
) {
  const scopes: ProfileScope[] = ["claude", "codex"];
  const apps = scope && scopes.includes(scope) ? [scope] : scopes;
  await Promise.all([
    resetQueriesAfterIdentityChange(
      queryClient,
      apps.flatMap(nativeIdentityQueryKeys),
    ),
    ...[
      ["profiles"],
      ["mcp", "all"],
      ["skills", "installed"],
      ["skills", "unmanaged"],
      ["prompts"],
      proxyKeys.takeoverStatus,
      proxyKeys.status,
      ...(apps.includes("claude") ? claudeLoginQueryKeys : []),
      ...apps.map((app) => ["providers", app]),
    ].map((queryKey) =>
      invalidateQueriesAfterChange(queryClient, { queryKey }),
    ),
  ]);
}
const updateTrayMenuSafely = async () => {
  try {
    await providersApi.updateTrayMenu();
  } catch (trayError) {
    console.error("Failed to update tray menu after profile change", trayError);
  }
};
export const useProfilesQuery = () => {
  return useQuery({
    queryKey: ["profiles"],
    queryFn: () => profilesApi.list(),
  });
};
export const useCreateProfileMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: ({ name, scope }: { name: string; scope: ProfileScope }) =>
      profilesApi.create(name, scope),
    onSuccess: async () => {
      await invalidateQueriesAfterChange(queryClient, {
        queryKey: ["profiles"],
      });
      await updateTrayMenuSafely();
      toast.success(t("profiles.createSuccess"), { closeButton: true });
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");
      toast.error(t("profiles.createFailed", { detail }), {
        closeButton: true,
      });
    },
  });
};
export const useUpdateProfileMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: ({
      id,
      name,
      resnapshot,
      scope,
    }: {
      id: string;
      name?: string;
      resnapshot?: boolean;
      scope?: ProfileScope;
    }) => profilesApi.update(id, { name, resnapshot, scope }),
    onSuccess: async () => {
      await invalidateQueriesAfterChange(queryClient, {
        queryKey: ["profiles"],
      });
      await updateTrayMenuSafely();
      toast.success(t("profiles.updateSuccess"), { closeButton: true });
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");
      toast.error(t("profiles.updateFailed", { detail }), {
        closeButton: true,
      });
    },
  });
};
export const useDeleteProfileMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (id: string) => profilesApi.delete(id),
    onSuccess: async () => {
      await invalidateQueriesAfterChange(queryClient, {
        queryKey: ["profiles"],
      });
      await updateTrayMenuSafely();
      toast.success(t("profiles.deleteSuccess"), { closeButton: true });
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");
      toast.error(t("profiles.deleteFailed", { detail }), {
        closeButton: true,
      });
    },
  });
};
export const useClearProfileMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (scope: ProfileScope) => profilesApi.clearCurrent(scope),
    onSuccess: async () => {
      await invalidateQueriesAfterChange(queryClient, {
        queryKey: ["profiles"],
      });
      await updateTrayMenuSafely();
      toast.success(t("profiles.clearSuccess"), { closeButton: true });
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");
      toast.error(t("profiles.applyFailed", { detail }), {
        closeButton: true,
      });
    },
  });
};
export const useApplyProfileMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: async ({ id, scope }: { id: string; scope: ProfileScope }) => {
      const changeId = crypto.randomUUID();
      try {
        return await profilesApi.apply(id, scope, changeId);
      } finally {
        try {
          await invalidateProfileCaches(queryClient, scope, changeId);
        } catch (error) {
          console.error(
            "Failed to refresh state after applying profile",
            error,
          );
        }
      }
    },
    onSuccess: (warnings) => {
      if (warnings.length > 0) {
        toast.warning(
          t("profiles.applyWarnings", {
            warningCount: warnings.length,
            details: warnings.join("\n"),
          }),
          { closeButton: true, duration: 10000 },
        );
      } else {
        toast.success(t("profiles.applySuccess"), { closeButton: true });
      }
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");
      toast.error(t("profiles.applyFailed", { detail }), {
        closeButton: true,
      });
    },
  });
};
