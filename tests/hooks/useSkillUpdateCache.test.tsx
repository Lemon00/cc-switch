import type { PropsWithChildren } from "react";
import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  useCheckSkillUpdates,
  useUninstallSkill,
  useUpdateSkill,
} from "@/hooks/useSkills";
import type { InstalledSkill, SkillUpdateCheckResult } from "@/lib/api/skills";

const api = vi.hoisted(() => ({
  checkUpdates: vi.fn(),
  uninstallUnified: vi.fn(),
  updateSkill: vi.fn(),
}));
vi.mock("@/lib/api/skills", () => ({ skillsApi: api }));

const updatesKey = ["skills", "updates"];
const report: SkillUpdateCheckResult = {
  updates: [
    { id: "alpha", name: "Alpha", remoteHash: "new-alpha" },
    { id: "beta", name: "Beta", remoteHash: "new-beta" },
  ],
  failures: [{ owner: "o", name: "r", branch: "main", error: "offline" }],
};
const updated: InstalledSkill = {
  id: "alpha",
  name: "Alpha",
  directory: "alpha",
  apps: { claude: true, codex: false, opencode: false },
  installedAt: 1,
  updatedAt: 2,
  contentHash: "new-alpha",
};

describe.each([
  ["uninstall", useUninstallSkill],
  ["update", useUpdateSkill],
] as const)("Skills update cache after %s", (_operation, useChange) => {
  beforeEach(() => {
    vi.resetAllMocks();
    api.uninstallUnified.mockResolvedValue({});
    api.updateSkill.mockResolvedValue(updated);
  });

  it.each([false, true])(
    "discards an older check without losing unrelated cached results (cached=%s)",
    async (cached) => {
      const client = new QueryClient({
        defaultOptions: {
          queries: { retry: false },
          mutations: { retry: false },
        },
      });
      const wrapper = ({ children }: PropsWithChildren) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      );
      if (cached) client.setQueryData(updatesKey, report);
      let resolveCheck!: (value: SkillUpdateCheckResult) => void;
      api.checkUpdates.mockReturnValueOnce(
        new Promise<SkillUpdateCheckResult>((resolve) => {
          resolveCheck = resolve;
        }),
      );
      const view = renderHook(
        () => ({ check: useCheckSkillUpdates(), change: useChange() }),
        { wrapper },
      );
      try {
        let checking!: Promise<unknown>;
        act(() => {
          checking = view.result.current.check.refetch();
        });
        await waitFor(() => expect(api.checkUpdates).toHaveBeenCalledOnce());
        await act(async () => {
          await view.result.current.change.mutateAsync("alpha");
        });
        // The invoke may still finish after React Query cancellation.
        await act(async () => {
          resolveCheck(report);
          await checking;
        });
        expect(client.getQueryData(updatesKey)).toEqual(
          cached ? { ...report, updates: [report.updates[1]] } : undefined,
        );
        expect(api.checkUpdates).toHaveBeenCalledOnce();

        // A subsequent explicit check is still allowed to publish fresh results.
        api.checkUpdates.mockResolvedValueOnce({ updates: [], failures: [] });
        await act(async () => {
          await view.result.current.check.refetch();
        });
        expect(client.getQueryData(updatesKey)).toEqual({
          updates: [],
          failures: [],
        });
      } finally {
        view.unmount();
        client.clear();
      }
    },
  );
});
