import { Suspense, useEffect, useState, type ComponentType } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  render,
  screen,
  waitFor,
  fireEvent,
  within,
} from "@testing-library/react";
import { describe, it, expect, beforeAll, beforeEach, vi } from "vitest";
import { http, HttpResponse } from "msw";
import { providersApi } from "@/lib/api/providers";
import {
  resetProviderState,
  setCurrentProviderId,
  setLiveProviderIds,
  setProviders,
  setSettings,
} from "../msw/state";
import { emitTauriEvent } from "../msw/tauriMocks";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";
const toastSuccessMock = vi.fn();
const toastErrorMock = vi.fn();
const activeEditors = new Set<string>();
function useEditorResource(name: string) {
  useEffect(() => {
    activeEditors.add(name);
    return () => {
      activeEditors.delete(name);
    };
  }, [name]);
}
const skillsPanelMocks = vi.hoisted(() => ({
  initialViews: [] as string[],
}));
const windowMocks = vi.hoisted(() => ({
  isLinux: vi.fn(() => false),
  isMaximized: vi.fn(),
  isFullscreen: vi.fn(),
  isResizable: vi.fn(),
  scaleFactor: vi.fn(),
  setDecorations: vi.fn(async () => {}),
  resizeListeners: new Set<() => void>(),
  onResized: vi.fn(),
  onScaleChanged: vi.fn(),
}));
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isLinux: windowMocks.isLinux,
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => windowMocks,
}));
vi.mock("sonner", () => ({
  toast: {
    success: (...args: unknown[]) => toastSuccessMock(...args),
    error: (...args: unknown[]) => toastErrorMock(...args),
  },
}));
vi.mock("@/components/providers/ProviderList", () => ({
  ProviderList: ({
    providers,
    currentProviderId,
    onSwitch,
    onEdit,
    onDuplicate,
    onConfigureUsage,
    onOpenWebsite,
    onCreate,
    onDelete,
    onRemoveFromConfig,
  }: any) => (
    <div>
      <div data-testid="provider-list">{JSON.stringify(providers)}</div>
      <div data-testid="current-provider">{currentProviderId}</div>
      <button onClick={() => onSwitch(providers[currentProviderId])}>
        switch
      </button>
      <button onClick={() => onEdit(providers[currentProviderId])}>edit</button>
      <button onClick={() => onDuplicate(providers[currentProviderId])}>
        duplicate
      </button>
      <button onClick={() => onConfigureUsage(providers[currentProviderId])}>
        usage
      </button>
      <button onClick={() => onOpenWebsite("https://example.com")}>
        open-website
      </button>
      <button onClick={() => onDelete(Object.values(providers)[0])}>
        delete
      </button>
      <button onClick={() => onRemoveFromConfig?.(Object.values(providers)[0])}>
        remove
      </button>
      <button onClick={() => onCreate?.()}>create</button>
    </div>
  ),
}));
vi.mock("@/components/providers/AddProviderDialog", () => ({
  AddProviderDialog: ({ open, onOpenChange, onSubmit, appId }: any) => {
    useEditorResource("add");
    return open ? (
      <div data-testid="add-provider-dialog">
        <button
          onClick={() =>
            onSubmit({
              name: `New ${appId} Provider`,
              settingsConfig: {},
              category: "custom",
              sortIndex: 99,
            })
          }
        >
          confirm-add
        </button>
        <button onClick={() => onOpenChange(false)}>close-add</button>
      </div>
    ) : null;
  },
}));
vi.mock("@/components/providers/EditProviderDialog", async () => {
  const { useUnsavedChangesTracker } = await vi.importActual<
    typeof import("@/lib/unsavedChanges")
  >("@/lib/unsavedChanges");
  // 和真的编辑页一样登记改动（真的由 FullScreenPanel 的 trackUnsavedChanges 负责）
  const Body = ({ provider, onSubmit, onOpenChange }: any) => (
    <div data-testid="edit-provider-dialog" {...useUnsavedChangesTracker()}>
      <input aria-label="edit-field" />
      <button
        onClick={() =>
          onSubmit({
            provider: {
              ...provider,
              name: `${provider.name}-edited`,
            },
            originalId: provider.id,
          })
        }
      >
        confirm-edit
      </button>
      <button onClick={() => onOpenChange(false)}>close-edit</button>
    </div>
  );
  return {
    EditProviderDialog: (props: any) => {
      useEditorResource("edit");
      return props.open ? <Body {...props} /> : null;
    },
  };
});
vi.mock("@/components/UsageScriptModal", () => ({
  default: ({ isOpen, provider, onSave, onClose }: any) => {
    useEditorResource("usage");
    const [draft, setDraft] = useState("saved-script");
    return isOpen ? (
      <div data-testid="usage-modal">
        <span data-testid="usage-provider">{provider?.id}</span>
        <input
          aria-label="usage-draft"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
        />
        <button onClick={() => onSave("script-code")}>save-script</button>
        <button onClick={() => onClose()}>close-usage</button>
      </div>
    ) : null;
  },
}));
vi.mock("@/components/ConfirmDialog", () => ({
  ConfirmDialog: ({ isOpen, message, onConfirm, onCancel }: any) =>
    isOpen ? (
      <div data-testid="confirm-dialog">
        <div data-testid="confirm-message">{message}</div>
        <button onClick={() => onConfirm()}>confirm-delete</button>
        <button onClick={() => onCancel()}>cancel-delete</button>
      </div>
    ) : null,
}));
vi.mock("@/contexts/UpdateContext", () => ({
  useUpdate: () => ({ hasUpdate: false, updateInfo: null }),
}));
// 设置页要 ThemeProvider，这里只看导航进去时发生了什么
vi.mock("@/components/settings/SettingsPage", () => ({
  SettingsPage: () => <div data-testid="settings-page" />,
}));
vi.mock("@/components/skills/UnifiedSkillsPanel", () => ({
  // v7：Skills 的页头（添加 / 检查更新 / 存储与同步）在面板自己里面
  default: ({ initialView }: { initialView?: string }) => {
    skillsPanelMocks.initialViews.push(initialView ?? "installed");
    return <div data-testid="unified-skills-panel">{initialView}</div>;
  },
}));
vi.mock("@/components/mcp/McpPanel", () => ({
  default: ({ open, onOpenChange }: any) =>
    open ? (
      <div data-testid="mcp-panel">
        <button onClick={() => onOpenChange(false)}>close-mcp</button>
      </div>
    ) : (
      <button onClick={() => onOpenChange(true)}>open-mcp</button>
    ),
}));
vi.mock("@/components/mcp/UnifiedMcpPanel", async () => {
  const { useUnsavedChangesTracker } = await vi.importActual<
    typeof import("@/lib/unsavedChanges")
  >("@/lib/unsavedChanges");
  // 当作一直开着的 MCP 编辑页：输入即登记未保存的修改
  const Body = () => (
    <div data-testid="mcp-editor" {...useUnsavedChangesTracker()}>
      <input aria-label="mcp-field" />
    </div>
  );
  return { default: Body };
});
/** 侧栏里的应用行（v7 侧栏取代了原来页头的应用切换器） */
const sidebarApp = (name: string) =>
  // 首次启动提示是模态对话框，会把侧栏标成 aria-hidden，所以带上 hidden
  within(document.querySelector("nav") as HTMLElement).getByRole("button", {
    name,
    hidden: true,
  });
const renderApp = (
  AppComponent: ComponentType,
  client = createTestQueryClient(),
) => {
  return render(
    <QueryClientProvider client={client}>
      <Suspense fallback={<div data-testid="loading">loading</div>}>
        <AppComponent />
      </Suspense>
    </QueryClientProvider>,
  );
};
describe("App integration with MSW", () => {
  it("refreshes universal children, failover lists and usage after partial synchronization", async () => {
    const client = createTestQueryClient();
    const { default: App } = await import("@/App");
    renderApp(App, client);
    await screen.findByTestId("provider-list");
    const keys = [
      ["failoverQueue", "claude"],
      ["availableProvidersForFailover", "codex"],
    ];
    const childUsage = ["usage", "script", "universal-codex-shared", "codex"];
    client.setQueryData(childUsage, { success: true });
    keys.forEach((key) => client.setQueryData(key, []));
    const unrelated = ["usage", "script", "ordinary", "codex"];
    client.setQueryData(unrelated, []);
    // Active queries may finish refetching before the event handler returns.
    const invalidated = new Set<string>();
    const unsubscribe = client.getQueryCache().subscribe((event) => {
      if (event.type === "updated" && event.query.state.isInvalidated) {
        invalidated.add(JSON.stringify(event.query.queryKey));
      }
    });
    await act(async () =>
      emitTauriEvent("universal-provider-synced", {
        id: "shared",
        action: "sync",
      }),
    );
    await waitFor(() =>
      keys.forEach((key) =>
        expect(invalidated.has(JSON.stringify(key))).toBe(true),
      ),
    );
    // Script credentials may have changed: clearing the old balance is stronger than invalidation.
    await waitFor(() => expect(client.getQueryData(childUsage)).toBeUndefined());
    expect(client.getQueryData(unrelated)).toEqual([]);
    expect(client.getQueryState(unrelated)?.isInvalidated).toBe(false);
    unsubscribe();
  });
  beforeAll(async () => {
    // Keep the first dynamic import's transform time out of individual UI tests.
    // A timed-out import otherwise resumes and mounts into a later test's DOM.
    await import("@/App");
  }, 60000);
  beforeEach(() => {
    resetProviderState();
    toastSuccessMock.mockReset();
    toastErrorMock.mockReset();
    skillsPanelMocks.initialViews = [];
    windowMocks.isLinux.mockReturnValue(false);
    windowMocks.isMaximized.mockResolvedValue(false);
    windowMocks.isFullscreen.mockResolvedValue(false);
    windowMocks.isResizable.mockResolvedValue(true);
    windowMocks.scaleFactor.mockResolvedValue(1);
    windowMocks.resizeListeners.clear();
    const listen = async (handler: () => void) => {
      windowMocks.resizeListeners.add(handler);
      return () => windowMocks.resizeListeners.delete(handler);
    };
    windowMocks.onResized.mockImplementation(listen);
    windowMocks.onScaleChanged.mockImplementation(listen);
    localStorage.removeItem("cc-switch-last-view");
    localStorage.removeItem("cc-switch-last-app");
  });
  it("loads other provider catalogs when their app is opened", async () => {
    setSettings({
      firstRunNoticeConfirmed: true,
      newLayoutNoticeConfirmed: true,
    });
    const client = createTestQueryClient();
    const { default: App } = await import("@/App");
    renderApp(App, client);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list")).toHaveTextContent("claude-1"),
    );
    await waitFor(() =>
      expect(client.getQueryData(["settings"])).toBeDefined(),
    );
    for (const app of ["codex", "opencode", "dsh", "agy"]) {
      expect(client.getQueryState(["providers", app])).toBeUndefined();
    }
    fireEvent.click(sidebarApp("Codex"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list")).toHaveTextContent("codex-1"),
    );
    expect(client.getQueryData(["providers", "codex"])).toBeDefined();
  });
  it("covers basic provider flows via real hooks", async () => {
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "claude-1",
      ),
    );
    fireEvent.click(sidebarApp("Codex"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "codex-1",
      ),
    );
    fireEvent.click(screen.getByText("usage"));
    expect(await screen.findByTestId("usage-modal")).toBeInTheDocument();
    fireEvent.click(screen.getByText("save-script"));
    fireEvent.click(screen.getByText("close-usage"));
    fireEvent.click(screen.getByText("create"));
    expect(
      await screen.findByTestId("add-provider-dialog"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText("confirm-add"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toMatch(
        /New codex Provider/,
      ),
    );
    fireEvent.click(screen.getByText("edit"));
    expect(
      await screen.findByTestId("edit-provider-dialog"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText("confirm-edit"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toMatch(
        /-edited/,
      ),
    );
    fireEvent.click(screen.getByText("switch"));
    fireEvent.click(screen.getByText("duplicate"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toMatch(/copy/),
    );
    fireEvent.click(screen.getByText("open-website"));
    emitTauriEvent("provider-switched", {
      appType: "codex",
      providerId: "codex-2",
    });
    expect(toastErrorMock).not.toHaveBeenCalled();
    expect(toastSuccessMock).toHaveBeenCalled();
  }, 20000);
  it("releases editor resources on close and starts reopened usage forms with saved data", async () => {
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list")).toHaveTextContent("claude-1"),
    );
    expect(activeEditors.size).toBe(0);
    for (const [open, close, name] of [
      ["create", "close-add", "add"],
      ["edit", "close-edit", "edit"],
      ["usage", "close-usage", "usage"],
    ]) {
      fireEvent.click(screen.getByText(open));
      const closeButton = await screen.findByText(close);
      expect(activeEditors).toEqual(new Set([name]));
      if (name === "usage") {
        fireEvent.change(screen.getByLabelText("usage-draft"), {
          target: { value: "unsaved-script" },
        });
      }
      fireEvent.click(closeButton);
      expect(activeEditors.size).toBe(0);
    }
    fireEvent.click(screen.getByText("usage"));
    expect(await screen.findByLabelText("usage-draft")).toHaveValue(
      "saved-script",
    );
    fireEvent.click(sidebarApp("Codex"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list")).toHaveTextContent("codex-1"),
    );
    expect(activeEditors.size).toBe(0);
  });
  it("does not close a reopened editor when an earlier save completes", async () => {
    let finish!: (saved: boolean) => void;
    const update = vi.spyOn(providersApi, "update").mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list")).toHaveTextContent("claude-1"),
    );
    fireEvent.click(screen.getByText("edit"));
    fireEvent.click(await screen.findByText("confirm-edit"));
    await waitFor(() => expect(update).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByText("close-edit"));
    fireEvent.click(screen.getByText("edit"));
    const input = await screen.findByLabelText("edit-field");
    fireEvent.input(input, { target: { value: "new draft" } });
    await act(async () => finish(true));
    await waitFor(() => expect(toastSuccessMock).toHaveBeenCalled());
    // Include the cache refresh/onSettled chain after the success toast.
    await act(async () => {});
    expect(screen.getByLabelText("edit-field")).toBe(input);
    expect(input).toHaveValue("new draft");
    update.mockRestore();
  });
  it("refreshes the route pointer when the proxy fails over to another provider", async () => {
    let routeProviderId = "claude-1";
    let modeRequests = 0;
    server.use(
      http.post("http://tauri.local/get_app_mode", async ({ request }) => {
        const { appType } = (await request.json()) as {
          appType: string;
        };
        if (appType !== "claude") return;
        modeRequests += 1;
        return HttpResponse.json({
          mode: "route",
          attached: true,
          routeProviderId,
          directProviderId: "claude-1",
        });
      }),
    );
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() => expect(modeRequests).toBeGreaterThan(0));
    const before = modeRequests;
    // 故障转移只改后端的路由指针，再发 provider-switched
    routeProviderId = "claude-2";
    emitTauriEvent("provider-switched", {
      appType: "claude",
      providerId: "claude-2",
      source: "failover",
    });
    await waitFor(() => expect(modeRequests).toBeGreaterThan(before));
  });
  it("resets provider view scroll when switching apps", async () => {
    const { default: App } = await import("@/App");
    const { container } = renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "claude-1",
      ),
    );
    const mainScrollContainer = container.querySelector("main") as HTMLElement;
    // 列表的滚动区在模式行下面（切换式应用每个应用一份）
    const providerScrollContainer = () =>
      container.querySelector<HTMLElement>("#main-content");
    expect(mainScrollContainer).not.toBeNull();
    expect(providerScrollContainer()).not.toBeNull();
    mainScrollContainer.scrollTop = 320;
    mainScrollContainer.scrollLeft = 12;
    providerScrollContainer()!.scrollTop = 640;
    providerScrollContainer()!.scrollLeft = 24;
    fireEvent.click(sidebarApp("Codex"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "codex-1",
      ),
    );
    expect(mainScrollContainer.scrollTop).toBe(0);
    expect(mainScrollContainer.scrollLeft).toBe(0);
    expect(providerScrollContainer()!.scrollTop).toBe(0);
    expect(providerScrollContainer()!.scrollLeft).toBe(0);
  }, 10000);
  it("closes provider panels when navigating away from the app page", async () => {
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "claude-1",
      ),
    );
    // 面板只盖住内容区，侧栏还能点：切应用时编辑面板必须关掉，否则 Claude 的
    // 供应商会以 appId=codex 保存进 Codex
    fireEvent.click(screen.getByText("edit"));
    expect(
      await screen.findByTestId("edit-provider-dialog"),
    ).toBeInTheDocument();
    fireEvent.click(sidebarApp("Codex"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "codex-1",
      ),
    );
    expect(
      screen.queryByTestId("edit-provider-dialog"),
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByText("usage"));
    expect(await screen.findByTestId("usage-modal")).toBeInTheDocument();
    fireEvent.click(sidebarApp("nav.usage"));
    await waitFor(() =>
      expect(screen.queryByTestId("usage-modal")).not.toBeInTheDocument(),
    );
    fireEvent.click(sidebarApp("Codex"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "codex-1",
      ),
    );
    fireEvent.click(screen.getByText("create"));
    expect(
      await screen.findByTestId("add-provider-dialog"),
    ).toBeInTheDocument();
    fireEvent.keyDown(window, { key: ",", metaKey: true });
    expect(await screen.findByTestId("settings-page")).toBeInTheDocument();
    expect(screen.queryByTestId("add-provider-dialog")).not.toBeInTheDocument();
  }, 10000);
  it("asks before leaving an editor page with unsaved changes", async () => {
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "claude-1",
      ),
    );
    // 没改过：照常离开，不问
    fireEvent.click(screen.getByText("edit"));
    fireEvent.click(sidebarApp("Codex"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "codex-1",
      ),
    );
    expect(screen.queryByTestId("confirm-dialog")).not.toBeInTheDocument();
    // 改过：先问；继续编辑就留在原页
    // （ConfirmDialog 在这个文件里是 mock：只渲染消息和 confirm-delete / cancel-delete）
    fireEvent.click(screen.getByText("edit"));
    fireEvent.input(screen.getByLabelText("edit-field"), {
      target: { value: "draft" },
    });
    fireEvent.click(sidebarApp("Claude Code"));
    expect(await screen.findByTestId("confirm-message")).toHaveTextContent(
      "common.unsavedLeaveMessage",
    );
    fireEvent.click(screen.getByText("cancel-delete"));
    expect(
      await screen.findByTestId("edit-provider-dialog"),
    ).toBeInTheDocument();
    expect(screen.getByTestId("provider-list").textContent).toContain(
      "codex-1",
    );
    // ⌘, 也问；放弃后才离开
    fireEvent.keyDown(window, { key: ",", metaKey: true });
    expect(await screen.findByTestId("confirm-message")).toHaveTextContent(
      "common.unsavedLeaveMessage",
    );
    fireEvent.click(screen.getByText("confirm-delete"));
    expect(await screen.findByTestId("settings-page")).toBeInTheDocument();
    expect(
      screen.queryByTestId("edit-provider-dialog"),
    ).not.toBeInTheDocument();
  }, 10000);
  it("keeps the unsaved guard when re-clicking the current page", async () => {
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "claude-1",
      ),
    );
    fireEvent.click(sidebarApp("MCP"));
    fireEvent.input(await screen.findByLabelText("mcp-field"), {
      target: { value: "draft" },
    });
    // 再点当前页：不离开，所以不问，也不能把未保存登记清掉
    fireEvent.click(sidebarApp("MCP"));
    expect(screen.queryByTestId("confirm-dialog")).not.toBeInTheDocument();
    expect(await screen.findByTestId("mcp-editor")).toBeInTheDocument();
    // 之后真的离开时照样要问
    fireEvent.click(sidebarApp("nav.usage"));
    expect(await screen.findByTestId("confirm-message")).toHaveTextContent(
      "common.unsavedLeaveMessage",
    );
    fireEvent.click(screen.getByText("cancel-delete"));
    expect(await screen.findByTestId("mcp-editor")).toBeInTheDocument();
  }, 10000);
  it("shows toast when auto sync fails in background", async () => {
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "claude-1",
      ),
    );
    expect(() => {
      emitTauriEvent("webdav-sync-status-updated", null);
    }).not.toThrow();
    expect(toastErrorMock).not.toHaveBeenCalled();
    emitTauriEvent("webdav-sync-status-updated", {
      source: "auto",
      status: "error",
      error: "network timeout",
    });
    await waitFor(() => {
      expect(toastErrorMock).toHaveBeenCalled();
    });
    toastErrorMock.mockReset();
    expect(() => {
      emitTauriEvent("s3-sync-status-updated", null);
    }).not.toThrow();
    expect(toastErrorMock).not.toHaveBeenCalled();
    emitTauriEvent("s3-sync-status-updated", {
      source: "auto",
      status: "error",
      error: "s3 timeout",
    });
    await waitFor(() => {
      expect(toastErrorMock).toHaveBeenCalled();
    });
  });
  it.each([
    { options: { apiKey: "test-key" } },
    { npm: "@ai-sdk/openai-compatible", models: {} },
    { models: { "glm-5": { name: "GLM 5" } } },
  ])(
    "blocks incomplete OpenCode copies before saving or sorting: %j",
    async (settingsConfig) => {
      localStorage.setItem("cc-switch-last-app", "opencode");
      setProviders("opencode", {
        "opencode-go": {
          id: "opencode-go",
          name: "OpenCode Go",
          settingsConfig,
          sortIndex: 0,
        },
        other: { id: "other", name: "Other", settingsConfig: {}, sortIndex: 1 },
      });
      setCurrentProviderId("opencode", "opencode-go");
      setLiveProviderIds("opencode", ["opencode-go"]);
      const add = vi.spyOn(providersApi, "add");
      const sort = vi.spyOn(providersApi, "updateSortOrder");
      try {
        const { default: App } = await import("@/App");
        renderApp(App);
        await waitFor(() =>
          expect(screen.getByTestId("provider-list").textContent).toContain(
            "opencode-go",
          ),
        );
        fireEvent.click(screen.getByText("duplicate"));
        await waitFor(() =>
          expect(toastErrorMock).toHaveBeenCalledWith(
            "opencode.duplicateRequiresDefinition",
          ),
        );
        expect(add).not.toHaveBeenCalled();
        expect(sort).not.toHaveBeenCalled();
        expect(screen.getByTestId("provider-list").textContent).not.toContain(
          "opencode-go-copy",
        );
      } finally {
        add.mockRestore();
        sort.mockRestore();
      }
    },
  );
  it("duplicates complete OpenCode providers using an unused ID", async () => {
    localStorage.setItem("cc-switch-last-app", "opencode");
    setProviders("opencode", {
      custom: {
        id: "custom",
        name: "Custom",
        sortIndex: 0,
        settingsConfig: {
          npm: "@ai-sdk/openai-compatible",
          models: { "glm-5": { name: "GLM 5" } },
        },
      },
    });
    setCurrentProviderId("opencode", "custom");
    setLiveProviderIds("opencode", ["custom-copy"]);
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "custom",
      ),
    );
    fireEvent.click(screen.getByText("duplicate"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "custom-copy-2",
      ),
    );
    expect(toastErrorMock).not.toHaveBeenCalled();
  });
  it.each([
    { settingsConfig: { settings: { baseURL: "https://native.example" } } },
    {
      settingsConfig: { models: { "glm-5": { name: "GLM 5" } } },
      meta: { opencodeConfigFormat: "v2" as const },
    },
  ])(
    "blocks incomplete native OpenCode copies with a V2 message: %j",
    async ({ settingsConfig, meta }) => {
      localStorage.setItem("cc-switch-last-app", "opencode");
      setProviders("opencode", {
        native: {
          id: "native",
          name: "Native",
          settingsConfig,
          meta,
          sortIndex: 0,
        },
      });
      setCurrentProviderId("opencode", "native");
      setLiveProviderIds("opencode", ["native"]);
      const add = vi.spyOn(providersApi, "add");
      try {
        const { default: App } = await import("@/App");
        renderApp(App);
        await waitFor(() =>
          expect(screen.getByTestId("provider-list").textContent).toContain(
            "native",
          ),
        );
        fireEvent.click(screen.getByText("duplicate"));
        await waitFor(() =>
          expect(toastErrorMock).toHaveBeenCalledWith(
            "opencode.duplicateRequiresNativeDefinition",
          ),
        );
        expect(add).not.toHaveBeenCalled();
      } finally {
        add.mockRestore();
      }
    },
  );
  it("duplicates complete native OpenCode providers using an unused ID", async () => {
    localStorage.setItem("cc-switch-last-app", "opencode");
    setProviders("opencode", {
      native: {
        id: "native",
        name: "Native",
        sortIndex: 0,
        settingsConfig: {
          package: "@opencode/ai/providers/openai",
          models: { "gpt-5": { name: "GPT 5" } },
        },
        meta: { opencodeConfigFormat: "v2" },
      },
    });
    setCurrentProviderId("opencode", "native");
    setLiveProviderIds("opencode", ["native-copy"]);
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "native",
      ),
    );
    fireEvent.click(screen.getByText("duplicate"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "native-copy-2",
      ),
    );
    expect(toastErrorMock).not.toHaveBeenCalled();
  });
  it("duplicates DeepSeek Harness providers under a generated unused key", async () => {
    localStorage.setItem("cc-switch-last-app", "dsh");
    const provider = (id: string, name: string) => ({
      id,
      name,
      settingsConfig: {},
      category: "custom" as const,
      sortIndex: 0,
      createdAt: Date.now(),
    });
    setProviders("dsh", {
      kimi: provider("kimi", "Kimi"),
      "kimi-copy": provider("kimi-copy", "Kimi copy"),
    });
    setCurrentProviderId("dsh", "kimi");
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "kimi-copy",
      ),
    );
    fireEvent.click(screen.getByText("duplicate"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "kimi-copy-2",
      ),
    );
    expect(toastErrorMock).not.toHaveBeenCalledWith(
      expect.stringContaining("Provider key is required for dsh"),
    );
  });
  it("reports a native refresh failure when retrying the provider list", async () => {
    localStorage.setItem("cc-switch-last-app", "dsh");
    server.use(
      http.post("http://tauri.local/get_providers", async ({ request }) => {
        const { app } = (await request.json()) as {
          app: string;
        };
        if (app !== "dsh") return;
        return HttpResponse.text("catalog unavailable", { status: 500 });
      }),
      http.post("http://tauri.local/refresh_providers", () =>
        HttpResponse.text("native config unreadable", { status: 500 }),
      ),
    );
    const { default: App } = await import("@/App");
    renderApp(App);
    const retry = await screen.findByRole("button", {
      name: "common.retry",
      hidden: true,
    });
    await waitFor(() => expect(retry).toBeEnabled());
    fireEvent.click(retry);
    await waitFor(() =>
      expect(toastErrorMock).toHaveBeenCalledWith("native config unreadable", {
        closeButton: true,
      }),
    );
  });
  it("refreshes DeepSeek Harness provider membership after removing it from live config", async () => {
    localStorage.setItem("cc-switch-last-app", "dsh");
    let liveConfigManaged = true;
    let providerRequests = 0;
    server.use(
      http.post("http://tauri.local/get_providers", async ({ request }) => {
        const { app } = (await request.json()) as {
          app: string;
        };
        if (app !== "dsh") return;
        providerRequests += 1;
        return HttpResponse.json({
          custom: {
            id: "custom",
            name: "Custom DeepSeek Harness",
            settingsConfig: {},
            meta: { liveConfigManaged },
          },
        });
      }),
      http.post(
        "http://tauri.local/remove_provider_from_live_config",
        async ({ request }) => {
          expect(await request.json()).toEqual({ id: "custom", app: "dsh" });
          liveConfigManaged = false;
          return HttpResponse.json(true);
        },
      ),
    );
    const { default: App } = await import("@/App");
    renderApp(App);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list")).toHaveTextContent(
        '"liveConfigManaged":true',
      ),
    );
    const requestsBeforeRemoval = providerRequests;
    fireEvent.click(screen.getByText("remove"));
    fireEvent.click(screen.getByText("confirm-delete"));
    await waitFor(() =>
      expect(screen.queryByTestId("confirm-dialog")).not.toBeInTheDocument(),
    );
    expect(liveConfigManaged).toBe(false);
    await waitFor(() =>
      expect(screen.getByTestId("provider-list")).toHaveTextContent(
        '"liveConfigManaged":false',
      ),
    );
    expect(providerRequests).toBeGreaterThan(requestsBeforeRemoval);
    expect(screen.getByTestId("provider-list")).toHaveTextContent(
      "Custom DeepSeek Harness",
    );
  });
  it("shows toast when duplicate cannot load live provider ids", async () => {
    setProviders("opencode", {
      deepseek: {
        id: "deepseek",
        name: "DeepSeek",
        settingsConfig: {
          npm: "@ai-sdk/openai-compatible",
          options: { baseURL: "https://api.deepseek.com", apiKey: "test-key" },
          models: { "deepseek-chat": { name: "DeepSeek Chat" } },
        },
        category: "custom",
        sortIndex: 0,
        createdAt: Date.now(),
      },
    });
    setCurrentProviderId("opencode", "deepseek");
    const liveIdsSpy = vi
      .spyOn(providersApi, "getOpenCodeLiveProviderIds")
      .mockRejectedValueOnce(new Error("broken config"));
    const { default: App } = await import("@/App");
    renderApp(App);
    fireEvent.click(sidebarApp("OpenCode"));
    await waitFor(() =>
      expect(screen.getByTestId("provider-list").textContent).toContain(
        "deepseek",
      ),
    );
    fireEvent.click(screen.getByText("duplicate"));
    await waitFor(() => {
      expect(toastErrorMock).toHaveBeenCalledWith(
        expect.stringContaining("读取配置中的供应商标识失败"),
      );
    });
    expect(screen.getByTestId("provider-list").textContent).not.toContain(
      "deepseek-copy",
    );
    liveIdsSpy.mockRestore();
  });
  it("renders the Skills page with its own header", async () => {
    localStorage.setItem("cc-switch-last-view", "skills");
    const { default: App } = await import("@/App");
    renderApp(App);
    expect(await screen.findByTestId("unified-skills-panel")).toHaveTextContent(
      "installed",
    );
  });
  it("opens the old skillsDiscovery view as the Discover segment", async () => {
    localStorage.setItem("cc-switch-last-view", "skillsDiscovery");
    const { default: App } = await import("@/App");
    renderApp(App);
    expect(await screen.findByTestId("unified-skills-panel")).toHaveTextContent(
      "discover",
    );
  });
  it("shows all eight native resize cursors and restores existing inline styles", async () => {
    windowMocks.isLinux.mockReturnValue(true);
    setSettings({ useAppWindowControls: true });
    const { default: App } = await import("@/App");
    const { unmount } = renderApp(App);
    const header = document.querySelector("header")!;
    header.style.setProperty("cursor", "help", "important");
    const x = window.innerWidth;
    const y = window.innerHeight;
    await waitFor(() => {
      fireEvent.mouseMove(header, { clientX: x / 2, clientY: 1 });
      expect(header.style.cursor).toBe("ns-resize");
    });
    for (const [clientX, clientY, cursor] of [
      [x / 2, y - 1, "ns-resize"],
      [1, y / 2, "ew-resize"],
      [x - 1, y / 2, "ew-resize"],
      [1, 1, "nwse-resize"],
      [x - 1, y - 1, "nwse-resize"],
      [x - 1, 1, "nesw-resize"],
      [1, y - 1, "nesw-resize"],
    ] as const) {
      fireEvent.mouseMove(header, { clientX, clientY });
      expect(header.style.cursor).toBe(cursor);
      expect(header.style.getPropertyPriority("cursor")).toBe("important");
    }
    fireEvent.mouseMove(header, { clientX: x / 2, clientY: 30 });
    expect(header.style.cursor).toBe("help");
    expect(header.style.getPropertyPriority("cursor")).toBe("important");
    const icon = header.querySelector("svg")!;
    fireEvent.mouseMove(header, { clientX: x / 2, clientY: 1 });
    fireEvent.mouseMove(icon, { clientX: x / 2, clientY: 1 });
    expect(header.style.cursor).toBe("help");
    expect(icon.style.cursor).toBe("ns-resize");
    fireEvent.blur(window);
    expect(icon.style.cursor).toBe("");
    vi.stubGlobal("devicePixelRatio", 2);
    windowMocks.scaleFactor.mockResolvedValue(2);
    try {
      await act(async () => {
        windowMocks.resizeListeners.forEach((handler) => handler());
      });
      fireEvent.mouseMove(header, { clientX: x / 2, clientY: 9 });
      expect(header.style.cursor).toBe("ns-resize");
      fireEvent.mouseMove(header, { clientX: x / 2, clientY: 10 });
      expect(header.style.cursor).toBe("help");
      fireEvent.mouseMove(header, { clientX: x / 2, clientY: 1 });
      unmount();
    } finally {
      vi.unstubAllGlobals();
    }
    expect(header.style.cursor).toBe("help");
  });
  it("lets the top edge resize before Tauri dragging without blocking inner-header or button events", async () => {
    windowMocks.isLinux.mockReturnValue(true);
    setSettings({ useAppWindowControls: true });
    const { default: App } = await import("@/App");
    renderApp(App);
    const header = document.querySelector("header")!;
    await waitFor(() => {
      fireEvent.mouseMove(header, { clientX: 500, clientY: 1 });
      expect(header.style.cursor).toBe("ns-resize");
    });
    // Tauri's drag-region script listens during document bubbling.
    const startDragging = vi.fn();
    const documentMouseDown = vi.fn((event: MouseEvent) => {
      const drag = (event.target as Element).getAttribute(
        "data-tauri-drag-region",
      );
      if (
        drag !== null &&
        drag !== "false" &&
        event.button === 0 &&
        (event.detail === 1 || event.detail === 2)
      ) {
        startDragging();
      }
    });
    document.addEventListener("mousedown", documentMouseDown);
    try {
      for (const detail of [1, 2]) {
        const edgePress = new MouseEvent("mousedown", {
          bubbles: true,
          cancelable: true,
          button: 0,
          detail,
          clientX: 500,
          clientY: 1,
        });
        header.dispatchEvent(edgePress);
        expect(edgePress.defaultPrevented).toBe(false);
      }
      expect(documentMouseDown).not.toHaveBeenCalled();
      expect(startDragging).not.toHaveBeenCalled();
      fireEvent.mouseDown(header, {
        button: 0,
        detail: 1,
        clientX: 500,
        clientY: 30,
      });
      fireEvent.mouseDown(header, { button: 2, clientX: 500, clientY: 1 });
      fireEvent.mouseDown(header.querySelector("button")!, {
        button: 0,
        clientX: 500,
        clientY: 1,
      });
      expect(documentMouseDown).toHaveBeenCalledTimes(3);
      expect(startDragging).toHaveBeenCalledTimes(1);
    } finally {
      document.removeEventListener("mousedown", documentMouseDown);
    }
  });
  it("clears resize hints and leaves events alone when native resizing is unavailable", async () => {
    windowMocks.isLinux.mockReturnValue(true);
    setSettings({ useAppWindowControls: true });
    const { default: App } = await import("@/App");
    renderApp(App);
    const header = document.querySelector("header")!;
    const moveToEdge = () =>
      fireEvent.mouseMove(header, { clientX: 500, clientY: 1 });
    await waitFor(() => {
      moveToEdge();
      expect(header.style.cursor).toBe("ns-resize");
    });
    const documentMouseDown = vi.fn();
    document.addEventListener("mousedown", documentMouseDown);
    try {
      for (const [method, disabledValue] of [
        [windowMocks.isMaximized, true],
        [windowMocks.isFullscreen, true],
        [windowMocks.isResizable, false],
      ] as const) {
        method.mockResolvedValue(disabledValue);
        await act(async () => {
          windowMocks.resizeListeners.forEach((handler) => handler());
        });
        moveToEdge();
        expect(header.style.cursor).toBe("");
        fireEvent.mouseDown(header, { button: 0, clientX: 500, clientY: 1 });
        method.mockResolvedValue(!disabledValue);
        await act(async () => {
          windowMocks.resizeListeners.forEach((handler) => handler());
        });
        moveToEdge();
        expect(header.style.cursor).toBe("ns-resize");
      }
      expect(documentMouseDown).toHaveBeenCalledTimes(3);
    } finally {
      document.removeEventListener("mousedown", documentMouseDown);
    }
  });
});
