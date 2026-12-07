import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useRestoreGeneration } from "@/hooks/useRestoreGeneration";

const api = vi.hoisted(() => ({
  generation: vi.fn(),
  refreshExternalRestore: vi.fn(),
}));
vi.mock("@/lib/api/reliability", () => ({ reliabilityApi: api }));
describe("external restore generation", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    api.refreshExternalRestore.mockResolvedValue(undefined);
  });
  it("refreshes the host and discards data and late reads from before a restore", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    let resolve!: (value: string) => void;
    const oldRead = client
      .fetchQuery({
        queryKey: ["providers"],
        queryFn: () =>
          new Promise<string>((done) => {
            resolve = done;
          }),
      })
      .catch(() => undefined);
    client.setQueryData(["settings"], "old-settings");
    api.generation.mockResolvedValueOnce("before").mockResolvedValue("after");
    renderHook(useRestoreGeneration, {
      wrapper: ({ children }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => expect(api.generation).toHaveBeenCalledTimes(1));
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() =>
      expect(api.refreshExternalRestore).toHaveBeenCalledOnce(),
    );
    await waitFor(() =>
      expect(client.getQueryData(["settings"])).toBeUndefined(),
    );
    await act(async () => {
      resolve("obsolete provider");
      await oldRead;
    });
    expect(client.getQueryData(["providers"])).toBeUndefined();
  });
  it("retries a failed host refresh without acknowledging the new generation", async () => {
    const client = new QueryClient();
    api.generation.mockResolvedValueOnce("before").mockResolvedValue("after");
    api.refreshExternalRestore
      .mockRejectedValueOnce(new Error("busy"))
      .mockResolvedValue(undefined);
    const result = renderHook(useRestoreGeneration, {
      wrapper: ({ children }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => expect(api.generation).toHaveBeenCalledTimes(1));
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() =>
      expect(api.refreshExternalRestore).toHaveBeenCalledTimes(1),
    );
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() =>
      expect(api.refreshExternalRestore).toHaveBeenCalledTimes(2),
    );
    result.unmount();
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(api.generation).toHaveBeenCalledTimes(3);
  });
});
