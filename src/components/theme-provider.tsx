import { setWindowTheme } from "@/lib/api/desktopWindow";
import React, {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
type Theme = "light" | "dark" | "system";
interface ThemeProviderProps {
  children: React.ReactNode;
  defaultTheme?: Theme;
  storageKey?: string;
}
interface ThemeContextValue {
  theme: Theme;
  setTheme: (theme: Theme) => void;
}
const ThemeProviderContext = createContext<ThemeContextValue | undefined>(
  undefined,
);
/**
 * 切换 html 上的 light / dark。切换期间暂停所有过渡（`.theme-switching`），
 * 否则各处的 transition-colors 会让颜色一块块慢慢变过去。
 */
function applyColorScheme(isDark: boolean) {
  const root = window.document.documentElement;
  if (
    root.classList.contains("dark") === isDark &&
    root.classList.contains("light") === !isDark
  ) {
    return;
  }
  root.classList.add("theme-switching");
  root.classList.toggle("dark", isDark);
  root.classList.toggle("light", !isDark);
  // 强制重排一次，让不带过渡的新颜色先落定，再在第二帧恢复过渡。
  void window.document.body?.offsetHeight;
  window.requestAnimationFrame(() => {
    window.requestAnimationFrame(() => {
      root.classList.remove("theme-switching");
    });
  });
}
export function ThemeProvider({
  children,
  defaultTheme = "system",
  storageKey = "cc-switch-theme",
}: ThemeProviderProps) {
  const getInitialTheme = () => {
    if (typeof window === "undefined") {
      return defaultTheme;
    }
    try {
      const stored = window.localStorage.getItem(storageKey);
      if (stored === "light" || stored === "dark" || stored === "system") {
        return stored;
      }
    } catch {
      // A blocked/full storage area must not prevent the interface from mounting.
    }
    return defaultTheme;
  };
  const [theme, setThemeState] = useState<Theme>(getInitialTheme);
  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }
    try {
      window.localStorage.setItem(storageKey, theme);
    } catch {
      // Keep the selected theme in memory when persistence is unavailable.
    }
  }, [theme, storageKey]);
  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }
    if (theme !== "system") {
      applyColorScheme(theme === "dark");
      return;
    }
    const media = window.matchMedia?.("(prefers-color-scheme: dark)");
    const update = () => applyColorScheme(media?.matches ?? false);
    update();
    if (!media) return;
    if (media.addEventListener) {
      media.addEventListener("change", update);
      return () => media.removeEventListener("change", update);
    }
    media.addListener?.(update);
    return () => media.removeListener?.(update);
  }, [theme]);
  // Keep native title-bar choice independent of WebView media-query support.
  useEffect(() => {
    async function syncNativeTheme() {
      try {
        await setWindowTheme(theme);
      } catch (error) {
        console.debug("Failed to set native window theme:", error);
      }
    }
    void syncNativeTheme();
  }, [theme]);
  const value = useMemo<ThemeContextValue>(
    () => ({
      theme,
      setTheme: (nextTheme: Theme) => {
        if (nextTheme === theme) return;
        setThemeState(nextTheme);
      },
    }),
    [theme],
  );
  return (
    <ThemeProviderContext.Provider value={value}>
      {children}
    </ThemeProviderContext.Provider>
  );
}
export function useTheme() {
  const context = useContext(ThemeProviderContext);
  if (context === undefined) {
    throw new Error("useTheme must be used within a ThemeProvider");
  }
  return context;
}
