import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";

export interface RawTrayNavigation {
  app?: string;
  section?: string;
  intent?: string;
  providerId?: string;
}
export const trayNavigationApi = {
  take: () => invoke<RawTrayNavigation | null>("take_tray_navigation"),
  pageSeen: (appType: AppId) => invoke<void>("tray_app_page_seen", { appType }),
};
