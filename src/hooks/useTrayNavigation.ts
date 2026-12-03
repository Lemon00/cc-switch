import { APP_IDS } from "@/config/appCapabilities";
import type { AppId } from "@/lib/api/types";
import { SETTINGS_SECTIONS, type SettingsSection } from "@/lib/navigation";
import { cleanupTauriListener } from "@/lib/tauriEventCleanup";
import {
  trayNavigationApi,
  type RawTrayNavigation,
} from "@/lib/api/trayNavigation";
import { listen, type UnlistenFn } from "@/lib/api/desktopEvents";
import { useEffect, useRef } from "react";
/** 托盘让主界面去的地方（后端 `tray::TrayNavigation`）。 */
export interface TrayNavigation {
  app?: AppId;
  section?: SettingsSection;
  /** `needsRoute`：弹「需要路由」对话框；`add`：开始添加供应商 */
  intent?: "needsRoute" | "add";
  providerId?: string;
}
export function parseTrayNavigation(
  raw: RawTrayNavigation | null | undefined,
): TrayNavigation | null {
  if (!raw) return null;
  const section = SETTINGS_SECTIONS.find((s) => s === raw.section);
  if (section) return { section };
  const app = APP_IDS.find((id) => id === raw.app);
  if (!app) return null;
  const intent =
    raw.intent === "needsRoute" || raw.intent === "add"
      ? raw.intent
      : undefined;
  if (intent === "needsRoute" && !raw.providerId) return { app };
  return { app, intent, providerId: raw.providerId };
}
// Survives React remounts in this WebView. If an ack fails, retry the ack,
// not the navigation. The backend retains only the latest intent.
let lastHandledId: string | undefined;
/**
 * 托盘里点「打开 X 页面」「（需要路由）…」「添加供应商…」和问题区：后端先打开主窗口，留下一条
 * 导航再发 `tray-navigate`。轻量模式下窗口是新建的，事件可能早于监听，所以挂载时也取一次。
 */
export function useTrayNavigation(
  onNavigate: (navigation: TrayNavigation) => void,
): void {
  const handlerRef = useRef(onNavigate);
  handlerRef.current = onNavigate;
  useEffect(() => {
    let disposed = false;
    let unlisten: UnlistenFn | undefined;
    let taking = false;
    let takeAgain = false;
    const take = async () => {
      if (disposed) return;
      takeAgain = true;
      if (taking) return;
      taking = true;
      try {
        do {
          takeAgain = false;
          try {
            const raw = await trayNavigationApi.peek();
            if (disposed) return;
            if (!raw) continue;
            if (!raw.id || raw.id !== lastHandledId) {
              const navigation = parseTrayNavigation(raw);
              if (navigation) handlerRef.current(navigation);
              lastHandledId = raw.id;
            }
            if (raw.id) await trayNavigationApi.acknowledge(raw.id);
          } catch (error) {
            console.error("Failed to take tray navigation", error);
          }
        } while (takeAgain && !disposed);
      } finally {
        taking = false;
      }
    };
    void (async () => {
      try {
        const off = await listen("tray-navigate", () => void take());
        if (disposed) {
          cleanupTauriListener(off, "tray-navigate");
          return;
        }
        unlisten = off;
      } catch (error) {
        console.error("Failed to subscribe tray-navigate event", error);
      }
      await take();
    })();
    return () => {
      disposed = true;
      if (unlisten) cleanupTauriListener(unlisten, "tray-navigate");
    };
  }, []);
}
/**
 * 主界面正显示某个应用的供应商页：告诉托盘这个应用的问题行处理过了（规格「打开过对应页面」）。
 * 切到这个页面、以及窗口重新拿到焦点时各报一次；`app` 为 null 表示当前不是应用页。
 */
export function useTrayAppPageSeen(app: AppId | null): void {
  useEffect(() => {
    if (!app) return;
    const report = () => {
      trayNavigationApi
        .pageSeen(app)
        .catch((error) =>
          console.error("Failed to report app page to tray", error),
        );
    };
    report();
    window.addEventListener("focus", report);
    return () => window.removeEventListener("focus", report);
  }, [app]);
}
