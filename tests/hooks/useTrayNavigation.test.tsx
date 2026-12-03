import { renderHook, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import {
  parseTrayNavigation,
  useTrayAppPageSeen,
  useTrayNavigation,
} from "@/hooks/useTrayNavigation";
import { server } from "../msw/server";
import { emitTauriEvent } from "../msw/tauriMocks";
const TAURI_ENDPOINT = "http://tauri.local";
/** 后端留下的导航：取一次就清空（同 `tray::take_tray_navigation`） */
function pendingNavigation(initial: unknown) {
  let pending: unknown = initial;
  server.use(
    http.post(`${TAURI_ENDPOINT}/take_tray_navigation`, () => {
      const value = pending;
      pending = null;
      return HttpResponse.json(value as any);
    }),
  );
  return (next: unknown) => {
    pending = next;
  };
}
describe("parseTrayNavigation", () => {
  it("drops unknown targets and incomplete needs-route requests", () => {
    expect(parseTrayNavigation(null)).toBeNull();
    expect(parseTrayNavigation({ app: "nope" })).toBeNull();
    expect(parseTrayNavigation({ section: "nope" })).toBeNull();
    expect(parseTrayNavigation({ app: "codex", intent: "needsRoute" })).toEqual(
      { app: "codex" },
    );
  });
});
describe("useTrayNavigation", () => {
  it("redelivers an unacknowledged peek to the replacement window exactly once", async () => {
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => {
      release = resolve;
    });
    let peeks = 0;
    let pending = true;
    let acks = 0;
    server.use(
      http.post(
        `${TAURI_ENDPOINT}/take_tray_navigation`,
        async ({ request }) => {
          const { peek } = (await request.json()) as { peek: boolean };
          const value = pending
            ? { id: "test-remount", app: "codex", intent: "add" }
            : null;
          if (!peek) pending = false;
          if (++peeks === 1) await blocked;
          return HttpResponse.json(value);
        },
      ),
      http.post(
        `${TAURI_ENDPOINT}/acknowledge_tray_navigation`,
        async ({ request }) => {
          const { id } = (await request.json()) as { id: string };
          if (id === "test-remount") pending = false;
          acks++;
          return HttpResponse.json(null);
        },
      ),
    );
    const old = vi.fn(),
      next = vi.fn();
    const first = renderHook(() => useTrayNavigation(old));
    await waitFor(() => expect(peeks).toBe(1));
    first.unmount();
    renderHook(() => useTrayNavigation(next));
    await waitFor(() => expect(acks).toBe(1));
    release();
    emitTauriEvent("tray-navigate", null);
    await waitFor(() => expect(peeks).toBe(3));
    expect(old).not.toHaveBeenCalled();
    expect(next).toHaveBeenCalledOnce();
    expect(pending).toBe(false);
  });
  it("serializes takes while another navigation response is pending", async () => {
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => {
      release = resolve;
    });
    let calls = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/take_tray_navigation`, async () => {
        calls++;
        if (calls === 1) {
          await blocked;
          return HttpResponse.json({ app: "claude" });
        }
        return HttpResponse.json({ app: "codex" });
      }),
    );
    const onNavigate = vi.fn();
    renderHook(() => useTrayNavigation(onNavigate));
    await waitFor(() => expect(calls).toBe(1));
    emitTauriEvent("tray-navigate", null);
    emitTauriEvent("tray-navigate", null);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(calls).toBe(1);
    release();
    await waitFor(() => expect(onNavigate).toHaveBeenCalledTimes(2));
    expect(onNavigate.mock.calls.map(([value]) => value.app)).toEqual([
      "claude",
      "codex",
    ]);
    expect(calls).toBe(2);
  });
  it("does not consume queued navigation after unmount", async () => {
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => {
      release = resolve;
    });
    let calls = 0;
    server.use(
      http.post(`${TAURI_ENDPOINT}/take_tray_navigation`, async () => {
        calls++;
        await blocked;
        return HttpResponse.json({ app: "claude" });
      }),
    );
    const onNavigate = vi.fn();
    const { unmount } = renderHook(() => useTrayNavigation(onNavigate));
    await waitFor(() => expect(calls).toBe(1));
    emitTauriEvent("tray-navigate", null);
    unmount();
    release();
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(calls).toBe(1);
    expect(onNavigate).not.toHaveBeenCalled();
  });
  it("takes a navigation left before the window existed", async () => {
    pendingNavigation({ app: "codex" });
    const onNavigate = vi.fn();
    renderHook(() => useTrayNavigation(onNavigate));
    await waitFor(() =>
      expect(onNavigate).toHaveBeenCalledWith({
        app: "codex",
        intent: undefined,
        providerId: undefined,
      }),
    );
    expect(onNavigate).toHaveBeenCalledTimes(1);
  });
});
describe("useTrayAppPageSeen", () => {
  it("reports the app page when shown and when the window regains focus", async () => {
    const seen: unknown[] = [];
    server.use(
      http.post(`${TAURI_ENDPOINT}/tray_app_page_seen`, async ({ request }) => {
        seen.push(await request.json());
        return HttpResponse.json(null);
      }),
    );
    const { rerender } = renderHook(
      ({ app }: { app: "codex" | null }) => useTrayAppPageSeen(app),
      { initialProps: { app: null as "codex" | null } },
    );
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(seen).toEqual([]);
    rerender({ app: "codex" });
    await waitFor(() => expect(seen).toEqual([{ appType: "codex" }]));
    window.dispatchEvent(new Event("focus"));
    await waitFor(() => expect(seen).toHaveLength(2));
  });
});
