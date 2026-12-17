import type {
  Provider,
  ProviderMeta,
  UniversalProvider,
  UniversalProvidersMap,
  UnreadableEntry,
} from "@/types";
import type { RouteSwitchResult } from "@/types/proxy";
import { cleanupTauriListener } from "@/lib/tauriEventCleanup";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { AppId } from "./types";
export interface ProviderSortUpdate {
  id: string;
  sortIndex: number;
}
export interface ProviderSwitchEvent {
  appType: AppId;
  providerId: string;
  profileScope?: "claude" | "codex";
  profileChangeId?: string;
}
export interface SwitchResult {
  warnings: string[];
  route?: RouteSwitchResult;
}
export interface OpenTerminalOptions {
  cwd?: string;
  /** 启动时跳过权限确认：Claude Code 与 agy 加 `--dangerously-skip-permissions`，Codex 加 `--dangerously-bypass-approvals-and-sandbox` */
  skipPermissions?: boolean;
  /** 追加在生成的参数后面，后端按空白拆分、引号括起的算一个 */
  extraArgs?: string;
  agyAccountId?: string;
  confirmAgySwitch?: boolean;
}
/** 编辑器保存时，live 里的键在编辑期间被别的程序改过怎么办。 */
export type EditorConflictPolicy = "refuse" | "keepMine" | "keepTheirs";
/** 编辑器保存随供应商一起提交：打开时显示的完整配置，用来三方比较。 */
export interface ProviderEditorSave {
  base: Record<string, unknown>;
  /** 新增对话框：投影成 `base` 的那份草稿（预设或模板）。后端按它区分预设带的和从 live 带进来的字段。 */
  draft?: Record<string, unknown>;
  onConflict?: EditorConflictPolicy;
}
/** 行里保存着、但不随切换生效的字段。 */
export interface ProviderEditorInactiveField {
  path: string[];
  value: unknown;
}
/** 编辑器底部 JSON 的显示内容：切到这个供应商之后配置文件会是什么样。 */
export interface ProviderEditorView {
  settings: Record<string, unknown>;
  inactive: ProviderEditorInactiveField[];
}
/** Old consumers receive the full catalog. Query reconciliation only needs acknowledgement. */
function refreshCatalog(app: AppId): Promise<Record<string, Provider>>;
function refreshCatalog(app: AppId, includeCatalog: false): Promise<null>;
function refreshCatalog(
  app: AppId,
  includeCatalog = true,
): Promise<Record<string, Provider> | null> {
  return invoke(
    "refresh_providers",
    includeCatalog ? { app } : { app, includeCatalog },
  );
}
export const providersApi = {
  async getAll(appId: AppId): Promise<Record<string, Provider>> {
    return await invoke("get_providers", { app: appId });
  },
  /** Import native changes explicitly; getAll only reads the saved catalog. */
  refresh: refreshCatalog,
  async getCurrent(appId: AppId): Promise<string> {
    return await invoke("get_current_provider", { app: appId });
  },
  async add(
    provider: Provider,
    appId: AppId,
    addToLive?: boolean,
    editorSave?: ProviderEditorSave,
  ): Promise<boolean> {
    return await invoke("add_provider", {
      provider,
      app: appId,
      addToLive,
      ...(editorSave ? { editorSave } : {}),
    });
  },
  async update(
    provider: Provider,
    appId: AppId,
    originalId?: string,
    editorSave?: ProviderEditorSave,
    expectedProvider?: Provider,
  ): Promise<boolean> {
    return await invoke("update_provider", {
      provider,
      app: appId,
      originalId,
      ...(editorSave ? { editorSave } : {}),
      ...(expectedProvider ? { expectedProvider } : {}),
    });
  },

  async getEditorView(
    appId: AppId,
    settingsConfig: Record<string, unknown>,
    category?: string,
    providerId?: string,
    meta?: ProviderMeta,
  ): Promise<ProviderEditorView> {
    return await invoke("get_provider_editor_view", {
      app: appId,
      settingsConfig,
      ...(category ? { category } : {}),
      ...(providerId ? { providerId } : {}),
      ...(meta ? { meta } : {}),
    });
  },
  async delete(id: string, appId: AppId): Promise<boolean> {
    return await invoke("delete_provider", { id, app: appId });
  },
  /** 库里读不出来的供应商：不在 getAll 里，只能删除 */
  async getUnreadable(appId: AppId): Promise<UnreadableEntry[]> {
    return await invoke("get_unreadable_providers", { app: appId });
  },
  /**
   * Remove provider from live config only (for additive mode apps like OpenCode)
   * Does NOT delete from database - provider remains in the list
   */
  async removeFromLiveConfig(id: string, appId: AppId): Promise<boolean> {
    return await invoke("remove_provider_from_live_config", { id, app: appId });
  },
  async switch(id: string, appId: AppId): Promise<SwitchResult> {
    return await invoke("switch_provider", { id, app: appId });
  },
  async importDefault(appId: AppId): Promise<boolean> {
    return await invoke("import_default_config", { app: appId });
  },
  async updateTrayMenu(): Promise<boolean> {
    return await invoke("update_tray_menu");
  },
  async updateSortOrder(
    updates: ProviderSortUpdate[],
    appId: AppId,
  ): Promise<boolean> {
    return await invoke("update_providers_sort_order", { updates, app: appId });
  },
  async onSwitched(
    handler: (event: ProviderSwitchEvent) => void | Promise<void>,
  ): Promise<UnlistenFn> {
    let active = true;
    const report = (error: unknown) => {
      console.error("Failed to handle provider-switched event", error);
    };
    const off = await listen<ProviderSwitchEvent>(
      "provider-switched",
      (event) => {
        if (!active) return;
        try {
          void Promise.resolve(handler(event.payload)).catch(report);
        } catch (error) {
          report(error);
        }
      },
    );
    return () => {
      if (!active) return;
      active = false;
      cleanupTauriListener(off, "provider-switched");
    };
  },
  /**
   * 打开指定提供商的终端
   * 任何提供商都可以打开终端，不受是否为当前激活提供商的限制
   * 终端会使用该提供商特定的 API 配置，不影响全局设置
   */
  async openTerminal(
    providerId: string,
    appId: AppId,
    options?: OpenTerminalOptions,
  ): Promise<boolean> {
    const { cwd, skipPermissions, extraArgs } = options ?? {};
    return await invoke("open_provider_terminal", {
      providerId,
      app: appId,
      cwd,
      skipPermissions,
      extraArgs,
      agyAccountId: options?.agyAccountId,
      confirmAgySwitch: options?.confirmAgySwitch,
    });
  },
  /**
   * 从 OpenCode live 配置导入供应商到数据库
   * OpenCode 特有功能：由于累加模式，用户可能已在 opencode.json 中配置供应商
   */
  async importOpenCodeFromLive(): Promise<number> {
    return await invoke("import_opencode_providers_from_live");
  },
  /**
   * 获取 OpenCode live 配置中的供应商 ID 列表
   * 用于前端判断供应商是否已添加到 opencode.json
   */
  async getOpenCodeLiveProviderIds(): Promise<string[]> {
    return await invoke("get_opencode_live_provider_ids");
  },
  /** OpenCode 顶层 model（`<provider>/<model>`），没写时为 null */
  async getOpenCodeDefaultModel(): Promise<string | null> {
    return await invoke("get_opencode_default_model");
  },
  async setOpenCodeDefaultModel(model: string): Promise<void> {
    await invoke("set_opencode_default_model", { model });
  },
};
// ============================================================================
// 统一供应商（Universal Provider）API
// ============================================================================
export const universalProvidersApi = {
  /**
   * 获取所有统一供应商
   */
  async getAll(): Promise<UniversalProvidersMap> {
    return await invoke("get_universal_providers");
  },
  /**
   * 获取单个统一供应商
   */
  async get(id: string): Promise<UniversalProvider | null> {
    return await invoke("get_universal_provider", { id });
  },
  /**
   * 添加或更新统一供应商
   */
  async upsert(provider: UniversalProvider): Promise<boolean> {
    return await invoke("upsert_universal_provider", { provider });
  },
  /**
   * 删除统一供应商
   */
  async delete(id: string): Promise<boolean> {
    return await invoke("delete_universal_provider", { id });
  },
  /**
   * 手动同步统一供应商到各应用
   */
  async sync(id: string): Promise<boolean> {
    return await invoke("sync_universal_provider", { id });
  },
};
