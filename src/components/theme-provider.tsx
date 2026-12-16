import React, {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { isLinux } from "@/lib/platform";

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

    const stored = window.localStorage.getItem(storageKey) as Theme | null;
    if (stored === "light" || stored === "dark" || stored === "system") {
      return stored;
    }

    return defaultTheme;
  };

  const [theme, setThemeState] = useState<Theme>(getInitialTheme);

  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }

    window.localStorage.setItem(storageKey, theme);
  }, [theme, storageKey]);

  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }

    if (theme !== "system") {
      applyColorScheme(theme === "dark");
      return;
    }

    const mediaQuery = window.matchMedia?.("(prefers-color-scheme: dark)");
    const readMediaDark = () => Boolean(mediaQuery?.matches);

    // Non-Linux platforms (macOS / Windows) receive live prefers-color-scheme
    // updates via matchMedia; follow mediaQuery directly without async IPC races.
    if (!isLinux()) {
      const applyMediaTheme = (event?: MediaQueryListEvent) => {
        applyColorScheme(
          typeof event?.matches === "boolean" ? event.matches : readMediaDark(),
        );
      };

      applyMediaTheme();
      mediaQuery?.addEventListener("change", applyMediaTheme);
      return () => {
        mediaQuery?.removeEventListener("change", applyMediaTheme);
      };
    }

    let isMounted = true;
    let inFlight = false;
    let pendingResync = false;

    const applyTheme = (isDark: boolean) => {
      if (!isMounted) return;
      applyColorScheme(isDark);
    };

    const syncSystemTheme = async (queueIfInFlight = false) => {
      if (!isMounted) return;
      if (inFlight) {
        if (queueIfInFlight) {
          pendingResync = true;
        }
        return;
      }

      inFlight = true;
      try {
        do {
          pendingResync = false;
          let resolved: boolean | null = null;
          try {
            const sysTheme = await invoke<string | null>("get_system_theme");
            if (sysTheme === "dark") {
              resolved = true;
            } else if (sysTheme === "light") {
              resolved = false;
            }
          } catch (e) {
            console.debug(
              "Failed to read system theme via get_system_theme:",
              e,
            );
          }

          if (!isMounted) return;
          // A fresh media change arrived while this probe was in flight:
          // discard the potentially stale result and re-probe immediately.
          if (pendingResync) continue;

          applyTheme(resolved ?? readMediaDark());
        } while (pendingResync && isMounted);
      } finally {
        inFlight = false;
      }
    };

    // Initial sync
    void syncSystemTheme();

    const handleMediaChange = () => {
      void syncSystemTheme(true);
    };
    mediaQuery?.addEventListener("change", handleMediaChange);

    // Fallback periodic polling for Linux/KDE Portal theme changes
    // which may not emit WebKit mediaQuery events.
    const intervalId = setInterval(() => {
      void syncSystemTheme();
    }, 2000);

    return () => {
      isMounted = false;
      clearInterval(intervalId);
      mediaQuery?.removeEventListener("change", handleMediaChange);
    };
  }, [theme]);

  // Sync native window theme (Windows/macOS title bar)
  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }

    let isCancelled = false;

    const updateNativeTheme = async (nativeTheme: string) => {
      if (isCancelled) return;
      try {
        await invoke("set_window_theme", { theme: nativeTheme });
      } catch (e) {
        // Ignore errors (e.g., when not running in Tauri)
        console.debug("Failed to set native window theme:", e);
      }
    };

    // When "system", pass "system" so Tauri uses None (follows OS theme natively).
    // This keeps the WebView's prefers-color-scheme in sync with the real OS theme,
    // allowing effect #3's media query listener to fire on system theme changes.
    if (theme === "system") {
      updateNativeTheme("system");
    } else {
      updateNativeTheme(theme);
    }

    return () => {
      isCancelled = true;
    };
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
