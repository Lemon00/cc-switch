import { invoke } from "@tauri-apps/api/core";
export { getCurrentWindow } from "@tauri-apps/api/window";
export const setWindowTheme = (theme: string) =>
  invoke<void>("set_window_theme", { theme });
export const openNativeLink = (url: string) =>
  invoke<void>("open_external", { url });
