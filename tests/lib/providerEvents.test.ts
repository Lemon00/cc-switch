import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { providersApi } from "@/lib/api/providers";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
const off = vi.fn();
const payload = { appType: "claude", providerId: "one" };
const emit = () => vi.mocked(listen).mock.calls[0][1]({
  event: "provider-switched",
  id: 0,
  payload,
});

beforeEach(() => {
  vi.mocked(listen).mockReset().mockResolvedValue(off);
  off.mockReset();
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => vi.restoreAllMocks());

describe("provider switch event API", () => {
  it.each([false, true])("handles callback failures (async=%s)", async (async) => {
    const error = new Error("refresh failed");
    const handler = async ? () => Promise.reject(error) : () => { throw error; };
    await providersApi.onSwitched(handler);
    expect(emit).not.toThrow();
    await Promise.resolve();
    expect(console.error).toHaveBeenCalledWith(
      "Failed to handle provider-switched event",
      error,
    );
  });
  it.each([false, true])("ignores late events and handles cleanup failures (async=%s)", async (async) => {
    const error = new Error("window closed");
    if (async) off.mockRejectedValue(error);
    else off.mockImplementation(() => { throw error; });
    const handler = vi.fn();
    const unsubscribe = await providersApi.onSwitched(handler);
    emit();
    expect(handler).toHaveBeenCalledWith(payload);
    expect(unsubscribe).not.toThrow();
    unsubscribe();
    emit();
    await Promise.resolve();
    expect(handler).toHaveBeenCalledTimes(1);
    expect(off).toHaveBeenCalledTimes(1);
    expect(console.error).toHaveBeenCalledWith(
      "Failed to unsubscribe provider-switched event",
      error,
    );
  });
  it("propagates a failed subscription so the caller can report it", async () => {
    vi.mocked(listen).mockRejectedValue("registration failed");
    await expect(providersApi.onSwitched(vi.fn())).rejects.toBe("registration failed");
    expect(off).not.toHaveBeenCalled();
  });
});
