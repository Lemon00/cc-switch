import { act, renderHook, waitFor } from "@testing-library/react";
import { StrictMode, type PropsWithChildren } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useEnvironmentConflicts } from "@/hooks/useEnvironmentConflicts";
import { checkEnvConflicts } from "@/lib/api/env";
import type { AppId } from "@/lib/api/types";
import type { EnvConflict } from "@/types/env";

vi.mock("@/lib/api/env", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/env")>()),
  checkEnvConflicts: vi.fn(),
}));

const check = vi.mocked(checkEnvConflicts);
const claude: EnvConflict = {
  varName: "ANTHROPIC_API_KEY",
  varValue: "old-value",
  sourceType: "system",
  sourcePath: "HKEY_CURRENT_USER\\Environment",
};
const codex: EnvConflict = { ...claude, varName: "OPENAI_API_KEY" };

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function renderEnvironment(activeApp: AppId = "claude") {
  return renderHook(({ app }) => useEnvironmentConflicts(app), {
    initialProps: { app: activeApp },
  });
}

beforeEach(() => {
  sessionStorage.clear();
  check.mockReset().mockResolvedValue([]);
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => vi.restoreAllMocks());

describe("useEnvironmentConflicts", () => {
  it("checks each supported app once at startup and skips unsupported app switches", async () => {
    const { rerender } = renderEnvironment();
    await act(async () => {});
    expect(check.mock.calls).toEqual([["claude"], ["codex"]]);
    for (const app of ["opencode", "dsh", "agy"] as const) rerender({ app });
    await act(async () => {});
    expect(check).toHaveBeenCalledTimes(2);
    rerender({ app: "codex" });
    await act(async () => {});
    expect(check.mock.calls).toEqual([["claude"], ["codex"], ["codex"]]);
  });

  it("replaces changed values and removes resolved conflicts without losing the other app", async () => {
    check.mockImplementation(async (app) => [
      app === "claude" ? claude : codex,
    ]);
    const { result, rerender } = renderEnvironment();
    await waitFor(() => expect(result.current.envConflicts).toHaveLength(2));
    const updated = { ...codex, varValue: "new-value" };
    check.mockResolvedValueOnce([updated]);
    rerender({ app: "codex" });
    await waitFor(() =>
      expect(result.current.envConflicts).toEqual([claude, updated]),
    );
    check.mockResolvedValueOnce([]);
    rerender({ app: "claude" });
    await waitFor(() => expect(result.current.envConflicts).toEqual([updated]));
    check.mockResolvedValueOnce([]);
    rerender({ app: "codex" });
    await waitFor(() => expect(result.current.envConflicts).toEqual([]));
    expect(result.current.showEnvBanner).toBe(false);
  });

  it("keeps fresh per-app results when a startup request finishes after a switch", async () => {
    const firstClaude = deferred<EnvConflict[]>();
    const firstCodex = deferred<EnvConflict[]>();
    check
      .mockReturnValueOnce(firstClaude.promise)
      .mockReturnValueOnce(firstCodex.promise)
      .mockResolvedValueOnce([]);
    const { result, rerender } = renderEnvironment();
    rerender({ app: "codex" });
    await act(async () => {});
    await act(async () => {
      firstClaude.resolve([claude]);
      firstCodex.resolve([codex]);
    });
    expect(result.current.envConflicts).toEqual([claude]);
    expect(result.current.envCheckFailure).toBeNull();
  });

  it("ignores an older successful response after a newer failure", async () => {
    const pending = deferred<EnvConflict[]>();
    check.mockResolvedValueOnce([]).mockReturnValueOnce(pending.promise);
    const { result, rerender } = renderEnvironment();
    check.mockRejectedValueOnce(new Error("latest failure"));
    rerender({ app: "codex" });
    await waitFor(() =>
      expect(result.current.envCheckFailure?.message).toBe(
        "codex: latest failure",
      ),
    );
    await act(async () => pending.resolve([codex]));
    expect(result.current.envConflicts).toEqual([]);
    expect(result.current.envCheckFailure?.message).toBe(
      "codex: latest failure",
    );
  });

  it("ignores late failures after retry or deletion has refreshed every app", async () => {
    const pending = deferred<EnvConflict[]>();
    check.mockReturnValueOnce(pending.promise).mockResolvedValueOnce([codex]);
    const { result } = renderEnvironment();
    await act(async () => result.current.refreshEnvConflicts());
    await act(async () => pending.reject(new Error("obsolete failure")));
    expect(result.current.envConflicts).toEqual([]);
    expect(result.current.envCheckFailure).toBeNull();
    expect(console.error).not.toHaveBeenCalled();
  });

  it("keeps one failure per app and clears only the app that recovers", async () => {
    check.mockRejectedValue(new Error("initial failure"));
    const { result, rerender } = renderEnvironment();
    await waitFor(() =>
      expect(result.current.envCheckFailure?.apps).toHaveLength(2),
    );
    check.mockRejectedValueOnce(new Error("new failure"));
    rerender({ app: "codex" });
    await waitFor(() =>
      expect(result.current.envCheckFailure?.message).toBe(
        "claude: initial failure\ncodex: new failure",
      ),
    );
    check.mockResolvedValue([]);
    rerender({ app: "claude" });
    await waitFor(() =>
      expect(result.current.envCheckFailure).toEqual({
        apps: ["codex"],
        message: "codex: new failure",
      }),
    );
    rerender({ app: "codex" });
    await waitFor(() => expect(result.current.envCheckFailure).toBeNull());
    expect(result.current.showEnvCheckFailureBanner).toBe(false);
  });

  it("does not publish, log, or start requests after unmount", async () => {
    const first = deferred<EnvConflict[]>();
    const second = deferred<EnvConflict[]>();
    check
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const { result, unmount } = renderEnvironment();
    const snapshot = result.current;
    unmount();
    await act(async () => {
      first.resolve([claude]);
      second.reject(new Error("window closed"));
      await snapshot.refreshEnvConflicts();
    });
    expect(result.current).toBe(snapshot);
    expect(check).toHaveBeenCalledTimes(2);
    expect(console.error).not.toHaveBeenCalled();
  });

  it("rejects responses from a cleaned-up StrictMode effect generation", async () => {
    const oldClaude = deferred<EnvConflict[]>();
    const oldCodex = deferred<EnvConflict[]>();
    check
      .mockReturnValueOnce(oldClaude.promise)
      .mockReturnValueOnce(oldCodex.promise);
    const wrapper = ({ children }: PropsWithChildren) => (
      <StrictMode>{children}</StrictMode>
    );
    const { result } = renderHook(() => useEnvironmentConflicts("claude"), {
      wrapper,
    });
    await act(async () => {});
    expect(check).toHaveBeenCalledTimes(4);
    await act(async () => {
      oldClaude.resolve([claude]);
      oldCodex.reject(new Error("obsolete failure"));
    });
    expect(result.current.envConflicts).toEqual([]);
    expect(result.current.envCheckFailure).toBeNull();
    expect(console.error).not.toHaveBeenCalled();
  });

  it("respects stored dismissal and keeps dismissal effective during pending checks", async () => {
    sessionStorage.setItem("env_banner_dismissed", "true");
    sessionStorage.setItem("env_check_failure_dismissed", "true");
    check
      .mockResolvedValueOnce([claude])
      .mockRejectedValueOnce("permission denied");
    const { result } = renderEnvironment();
    await waitFor(() => expect(result.current.envCheckFailure).not.toBeNull());
    expect(result.current.showEnvBanner).toBe(false);
    expect(result.current.showEnvCheckFailureBanner).toBe(false);
    const first = deferred<EnvConflict[]>();
    const second = deferred<EnvConflict[]>();
    check
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    let refresh!: Promise<void>;
    act(() => {
      refresh = result.current.refreshEnvConflicts();
    });
    expect(result.current.showEnvBanner).toBe(true);
    expect(result.current.showEnvCheckFailureBanner).toBe(true);
    act(() => {
      result.current.dismissEnvBanner();
      result.current.dismissEnvCheckFailureBanner();
    });
    await act(async () => {
      first.resolve([claude]);
      second.reject(new Error("permission denied again"));
      await refresh;
    });
    expect(result.current.showEnvBanner).toBe(false);
    expect(result.current.showEnvCheckFailureBanner).toBe(false);
    expect(sessionStorage.getItem("env_banner_dismissed")).toBe("true");
    expect(sessionStorage.getItem("env_check_failure_dismissed")).toBe("true");
  });

  it("keeps successful checks and dismissal working when session storage is blocked", async () => {
    for (const method of ["getItem", "setItem", "removeItem"] as const) {
      vi.spyOn(Storage.prototype, method).mockImplementation(() => {
        throw new Error("storage denied");
      });
    }
    check.mockImplementation(async (app) => (app === "claude" ? [claude] : []));
    const { result } = renderEnvironment();
    await waitFor(() => expect(result.current.envConflicts).toEqual([claude]));
    expect(result.current.envCheckFailure).toBeNull();
    act(() => result.current.dismissEnvBanner());
    expect(result.current.showEnvBanner).toBe(false);
    await act(async () => result.current.refreshEnvConflicts());
    expect(result.current.showEnvBanner).toBe(true);
    expect(result.current.envCheckFailure).toBeNull();
    expect(console.error).not.toHaveBeenCalled();
  });
});
