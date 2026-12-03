import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePromptActions } from "@/hooks/usePromptActions";
import type { AppId, Prompt } from "@/lib/api";
import type { PromptSnapshot } from "@/lib/api/prompts";
const mocks = vi.hoisted(() => ({
  getSnapshot: vi.fn(),
  enablePrompt: vi.fn(),
  upsertPrompt: vi.fn(),
  deletePrompt: vi.fn(),
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
}));
vi.mock("@/lib/api", () => ({
  promptsApi: {
    getSnapshot: mocks.getSnapshot,
    enablePrompt: mocks.enablePrompt,
    upsertPrompt: mocks.upsertPrompt,
    deletePrompt: mocks.deletePrompt,
  },
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
  }),
}));
vi.mock("sonner", () => ({
  toast: {
    error: mocks.toastError,
    success: mocks.toastSuccess,
  },
}));
interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T | PromiseLike<T>) => void;
  reject: (reason?: unknown) => void;
}
function createDeferred<T>(): Deferred<T> {
  let resolve!: Deferred<T>["resolve"];
  let reject!: Deferred<T>["reject"];
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}
function makePrompts(id: string, name: string): Record<string, Prompt> {
  return {
    [id]: {
      id,
      name,
      content: `${name} content`,
      enabled: false,
    },
  };
}
function renderPromptActions(initialAppId: AppId) {
  return renderHook(({ appId }: { appId: AppId }) => usePromptActions(appId), {
    initialProps: { appId: initialAppId },
  });
}
function snapshot(
  prompts: Record<string, Prompt>,
  fileContent: string | null = null,
): PromptSnapshot {
  return { prompts, fileContent };
}
describe("usePromptActions reload concurrency", () => {
  it("keeps imported prototype-like IDs during an optimistic toggle", async () => {
    const initialPrompts = makePrompts("__proto__", "Imported Prompt");
    mocks.getSnapshot.mockResolvedValue(snapshot(initialPrompts));
    const enable = createDeferred<void>();
    mocks.enablePrompt.mockReturnValueOnce(enable.promise);
    const { result } = renderPromptActions("claude");
    await act(async () => {
      await result.current.reload();
    });
    let toggled!: ReturnType<typeof result.current.toggleEnabled>;
    act(() => {
      toggled = result.current.toggleEnabled("__proto__", true);
    });
    expect(Object.keys(result.current.prompts)).toEqual(["__proto__"]);
    expect(result.current.prompts["__proto__"].enabled).toBe(true);
    await act(async () => {
      enable.resolve();
      await toggled;
    });
  });
  beforeEach(() => {
    localStorage.clear();
    mocks.getSnapshot.mockReset();
    mocks.enablePrompt.mockReset();
    mocks.enablePrompt.mockResolvedValue(undefined);
    mocks.upsertPrompt.mockReset();
    mocks.upsertPrompt.mockResolvedValue(undefined);
    mocks.deletePrompt.mockReset();
    mocks.deletePrompt.mockResolvedValue(undefined);
    mocks.toastError.mockReset();
    mocks.toastSuccess.mockReset();
  });
  it("does not let an older app request overwrite the current app", async () => {
    const claudeRequest = createDeferred<PromptSnapshot>();
    const codexRequest = createDeferred<PromptSnapshot>();
    mocks.getSnapshot.mockImplementation((appId: AppId) =>
      appId === "claude" ? claudeRequest.promise : codexRequest.promise,
    );
    const { result, rerender } = renderPromptActions("claude");
    let claudeReload!: Promise<boolean>;
    act(() => {
      claudeReload = result.current.reload();
    });
    rerender({ appId: "codex" });
    let codexReload!: Promise<boolean>;
    act(() => {
      codexReload = result.current.reload();
    });
    codexRequest.resolve(
      snapshot(
        makePrompts("codex-prompt", "Codex Prompt"),
        "codex live content",
      ),
    );
    await act(async () => {
      await codexReload;
    });
    expect(result.current.prompts).toEqual(
      makePrompts("codex-prompt", "Codex Prompt"),
    );
    expect(result.current.currentFileContent).toBe("codex live content");
    claudeRequest.resolve(
      snapshot(
        makePrompts("claude-prompt", "Claude Prompt"),
        "claude live content",
      ),
    );
    await act(async () => {
      await claudeReload;
    });
    expect(result.current.prompts).toEqual(
      makePrompts("codex-prompt", "Codex Prompt"),
    );
    expect(result.current.currentFileContent).toBe("codex live content");
    expect(mocks.getSnapshot).toHaveBeenCalledTimes(2);
    expect(mocks.getSnapshot).toHaveBeenLastCalledWith("codex");
  });
  it("keeps the newer result when same-app reloads finish out of order", async () => {
    const olderRequest = createDeferred<PromptSnapshot>();
    const newerRequest = createDeferred<PromptSnapshot>();
    mocks.getSnapshot
      .mockReturnValueOnce(olderRequest.promise)
      .mockReturnValueOnce(newerRequest.promise);
    const { result } = renderPromptActions("claude");
    let olderReload!: Promise<boolean>;
    let newerReload!: Promise<boolean>;
    act(() => {
      olderReload = result.current.reload();
      newerReload = result.current.reload();
    });
    newerRequest.resolve(
      snapshot(
        makePrompts("newer-prompt", "Newer Prompt"),
        "latest live content",
      ),
    );
    await act(async () => {
      await newerReload;
    });
    olderRequest.resolve(
      snapshot(
        makePrompts("older-prompt", "Older Prompt"),
        "older live content",
      ),
    );
    await act(async () => {
      await olderReload;
    });
    expect(result.current.prompts).toEqual(
      makePrompts("newer-prompt", "Newer Prompt"),
    );
    expect(result.current.currentFileContent).toBe("latest live content");
    expect(mocks.getSnapshot).toHaveBeenCalledTimes(2);
  });
  it("ignores an older request error while the current app is loading", async () => {
    const claudeRequest = createDeferred<PromptSnapshot>();
    const codexRequest = createDeferred<PromptSnapshot>();
    mocks.getSnapshot.mockImplementation((appId: AppId) =>
      appId === "claude" ? claudeRequest.promise : codexRequest.promise,
    );
    const { result, rerender } = renderPromptActions("claude");
    let claudeReload!: Promise<boolean>;
    act(() => {
      claudeReload = result.current.reload();
    });
    rerender({ appId: "codex" });
    let codexReload!: Promise<boolean>;
    act(() => {
      codexReload = result.current.reload();
    });
    await waitFor(() => expect(result.current.loading).toBe(true));
    claudeRequest.reject(new Error("stale Claude failure"));
    await act(async () => {
      await claudeReload;
    });
    expect(result.current.loading).toBe(true);
    expect(mocks.toastError).not.toHaveBeenCalled();
    codexRequest.resolve(snapshot(makePrompts("codex-prompt", "Codex Prompt")));
    await act(async () => {
      await codexReload;
    });
    expect(result.current.loading).toBe(false);
    expect(result.current.prompts).toEqual(
      makePrompts("codex-prompt", "Codex Prompt"),
    );
    expect(mocks.toastError).not.toHaveBeenCalled();
  });
  it("does not show an error when a pending reload fails after unmount", async () => {
    const request = createDeferred<PromptSnapshot>();
    mocks.getSnapshot.mockReturnValue(request.promise);
    const { result, unmount } = renderPromptActions("claude");
    let reload!: Promise<boolean>;
    act(() => {
      reload = result.current.reload();
    });
    unmount();
    request.reject(new Error("failure after unmount"));
    await act(async () => {
      await reload;
    });
    expect(mocks.toastError).not.toHaveBeenCalled();
  });
  it("hides the previous app prompts when the new app reload fails", async () => {
    const claudePrompts = makePrompts("claude-prompt", "Claude Prompt");
    mocks.getSnapshot
      .mockResolvedValueOnce(snapshot(claudePrompts, "claude live content"))
      .mockRejectedValueOnce(new Error("Codex load failed"));
    const { result, rerender } = renderPromptActions("claude");
    await act(async () => {
      expect(await result.current.reload()).toBe(true);
    });
    expect(result.current.prompts).toEqual(claudePrompts);
    expect(result.current.currentFileContent).toBe("claude live content");
    rerender({ appId: "codex" });
    expect(result.current.prompts).toEqual({});
    expect(result.current.currentFileContent).toBeNull();
    await act(async () => {
      expect(await result.current.reload()).toBe(false);
    });
    expect(result.current.loading).toBe(false);
    expect(result.current.prompts).toEqual({});
    expect(result.current.currentFileContent).toBeNull();
    expect(mocks.toastError).toHaveBeenCalledWith("prompts.loadFailed");
  });
  it("does not roll back the current app when an older app toggle fails", async () => {
    const claudePrompts = makePrompts("claude-prompt", "Claude Prompt");
    const codexPrompts = makePrompts("codex-prompt", "Codex Prompt");
    const enableRequest = createDeferred<void>();
    mocks.getSnapshot.mockImplementation(async (appId: AppId) =>
      snapshot(appId === "claude" ? claudePrompts : codexPrompts),
    );
    mocks.enablePrompt.mockReturnValueOnce(enableRequest.promise);
    const { result, rerender } = renderPromptActions("claude");
    await act(async () => {
      expect(await result.current.reload()).toBe(true);
    });
    let togglePromise!: ReturnType<typeof result.current.toggleEnabled>;
    act(() => {
      togglePromise = result.current.toggleEnabled("claude-prompt", true);
    });
    await waitFor(() => {
      expect(mocks.enablePrompt).toHaveBeenCalledWith(
        "claude",
        "claude-prompt",
      );
    });
    rerender({ appId: "codex" });
    await act(async () => {
      expect(await result.current.reload()).toBe(true);
    });
    expect(result.current.prompts).toEqual(codexPrompts);
    enableRequest.reject(new Error("stale Claude toggle failed"));
    await act(async () => {
      await expect(togglePromise).rejects.toThrow("stale Claude toggle failed");
    });
    expect(result.current.prompts).toEqual(codexPrompts);
    expect(result.current.currentFileContent).toBeNull();
  });
  it("keeps a saved prompt locally when the follow-up reload fails", async () => {
    const initialPrompts = makePrompts("existing", "Existing Prompt");
    const savedPrompt: Prompt = {
      id: "saved",
      name: "Saved Prompt",
      content: "Saved content",
      enabled: false,
    };
    mocks.getSnapshot
      .mockResolvedValueOnce(snapshot(initialPrompts))
      .mockRejectedValueOnce(new Error("refresh failed"));
    const { result } = renderPromptActions("claude");
    await act(async () => {
      expect(await result.current.reload()).toBe(true);
      expect(await result.current.savePrompt("saved", savedPrompt)).toBe(false);
    });
    expect(mocks.upsertPrompt).toHaveBeenCalledWith(
      "claude",
      "saved",
      savedPrompt,
      { prompt: null, fileContent: null },
    );
    expect(result.current.prompts).toEqual({
      ...initialPrompts,
      saved: savedPrompt,
    });
    expect(mocks.toastSuccess).toHaveBeenCalledWith("prompts.saveSuccess", {
      closeButton: true,
    });
  });
  it("retains the complete last snapshot when a native read fails", async () => {
    const prompts = makePrompts("active", "Active Prompt");
    prompts.active.enabled = true;
    mocks.getSnapshot
      .mockResolvedValueOnce(snapshot(prompts, prompts.active.content))
      .mockRejectedValueOnce(new Error("native file unreadable"));
    const { result } = renderPromptActions("claude");
    await act(async () => {
      expect(await result.current.reload()).toBe(true);
    });
    await act(async () => {
      expect(await result.current.reload()).toBe(false);
    });
    expect(result.current.prompts).toEqual(prompts);
    expect(result.current.currentFileContent).toBe(prompts.active.content);
    expect(result.current.getLatestPrompts()).toEqual(prompts);
    expect(mocks.toastError).toHaveBeenCalledWith("prompts.loadFailed");
  });
  it("never displays or persists prompt bodies across database sessions", async () => {
    const key = "cc-switch-cache:prompts.codex.v1";
    const previous = makePrompts("private", "Database A");
    localStorage.setItem(key, JSON.stringify(previous)); // previous version
    const first = renderPromptActions("codex");
    mocks.getSnapshot.mockResolvedValueOnce(snapshot(previous));
    await act(async () => {
      await first.result.current.reload();
    });
    expect(first.result.current.prompts).toEqual(previous);
    expect(localStorage.getItem(key)).toBeNull();
    first.unmount();
    localStorage.setItem(key, JSON.stringify(previous));
    const second = renderPromptActions("codex");
    mocks.getSnapshot.mockRejectedValueOnce(
      new Error("database B unavailable"),
    );
    await act(async () => {
      expect(await second.result.current.reload()).toBe(false);
    });
    expect(second.result.current.prompts).toEqual({});
    expect(second.result.current.currentFileContent).toBeNull();
    expect(second.result.current.getLatestPrompts()).toBeNull();
    expect(localStorage.getItem(key)).toBeNull();
  });
  it("saves with the native bytes belonging to the displayed snapshot", async () => {
    const prompts = makePrompts("active", "Active Prompt");
    prompts.active.enabled = true;
    mocks.getSnapshot.mockResolvedValue(snapshot(prompts, "  中文\r\n"));
    const { result } = renderPromptActions("codex");
    await act(async () => {
      await result.current.reload();
    });
    const edited = { ...prompts.active, content: "draft" };
    await act(async () => {
      await result.current.savePrompt("active", edited);
    });
    expect(mocks.upsertPrompt).toHaveBeenCalledWith("codex", "active", edited, {
      prompt: prompts.active,
      fileContent: "  中文\r\n",
    });
  });
  it("keeps a deleted prompt removed when the follow-up reload fails", async () => {
    const initialPrompts = {
      ...makePrompts("keep", "Keep Prompt"),
      ...makePrompts("remove", "Remove Prompt"),
    };
    mocks.getSnapshot
      .mockResolvedValueOnce(snapshot(initialPrompts))
      .mockRejectedValueOnce(new Error("refresh failed"));
    const { result } = renderPromptActions("claude");
    await act(async () => {
      expect(await result.current.reload()).toBe(true);
      expect(await result.current.deletePrompt("remove")).toBe(false);
    });
    expect(mocks.deletePrompt).toHaveBeenCalledWith("claude", "remove");
    expect(result.current.prompts).toEqual(makePrompts("keep", "Keep Prompt"));
    expect(mocks.toastSuccess).toHaveBeenCalledWith("prompts.deleteSuccess", {
      closeButton: true,
    });
  });
  it("keeps an optimistic toggle when the follow-up reload fails", async () => {
    const initialPrompts = makePrompts("toggle", "Toggle Prompt");
    const receipt = {
      prompt: { ...initialPrompts.toggle, enabled: true },
      previousActive: null,
      fileContent: initialPrompts.toggle.content,
      fileWasBlank: true,
    };
    mocks.enablePrompt.mockResolvedValueOnce(receipt);
    mocks.getSnapshot
      .mockResolvedValueOnce(snapshot(initialPrompts))
      .mockRejectedValueOnce(new Error("refresh failed"));
    const { result } = renderPromptActions("claude");
    await act(async () => {
      expect(await result.current.reload()).toBe(true);
    });
    await act(async () => {
      expect(await result.current.toggleEnabled("toggle", true)).toEqual({
        refreshed: false,
        receipt,
      });
    });
    expect(mocks.enablePrompt).toHaveBeenCalledWith("claude", "toggle");
    expect(result.current.prompts.toggle.enabled).toBe(true);
    expect(mocks.toastSuccess).toHaveBeenCalledWith("prompts.enableSuccess", {
      closeButton: true,
    });
  });
});
