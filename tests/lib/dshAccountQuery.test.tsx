import type { PropsWithChildren } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
  DSH_ACCOUNT_STATUS_KEY,
  resetDshAccountStatus,
  useDshAccountStatus,
} from "@/lib/query/dshAccount";

const { read } = vi.hoisted(() => ({ read: vi.fn() }));
vi.mock("@/lib/api/dsh", () => ({ dshApi: { accountStatus: read } }));

describe("DSH account identity", () => {
  it.each([true, false])(
    "discards an in-flight old identity even when the new read fails (cached=%s)",
    async (cached) => {
      const client = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });
      const old = {
        signedIn: true,
        wallets: [{ currency: "USD", balance: "1234" }],
      };
      if (cached)
        client.setQueryData(DSH_ACCOUNT_STATUS_KEY, old, { updatedAt: 1 });
      let finish!: (value: unknown) => void;
      read
        .mockReset()
        .mockImplementationOnce(
          () =>
            new Promise((resolve) => {
              finish = resolve;
            }),
        )
        .mockRejectedValueOnce(new Error("offline"));
      const { result, unmount } = renderHook(() => useDshAccountStatus(), {
        wrapper: ({ children }: PropsWithChildren) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      });
      await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
      await act(async () => {
        await resetDshAccountStatus(client);
        finish(old);
      });
      await waitFor(() => expect(result.current.isError).toBe(true));
      expect(result.current.data).toBeUndefined();
      expect(client.getQueryData(DSH_ACCOUNT_STATUS_KEY)).toBeUndefined();
      expect(read).toHaveBeenCalledTimes(2);
      unmount();
      client.clear();
    },
  );
});
