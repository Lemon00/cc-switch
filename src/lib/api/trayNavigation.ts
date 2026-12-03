import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";

export interface RawTrayNavigation {
  id?: string;
  app?: string;
  section?: string;
  intent?: string;
  providerId?: string;
}
export const trayNavigationApi = {
  peek: () =>
    invoke<RawTrayNavigation | null>("take_tray_navigation", { peek: true }),
  acknowledge: (id: string) =>
    invoke<void>("acknowledge_tray_navigation", { id }),
  pageSeen: (appType: AppId) => invoke<void>("tray_app_page_seen", { appType }),
};
