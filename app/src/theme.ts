import { useEffect, useState } from "react";

export type ThemePreference = "system" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";

export const THEME_KEY = "herald.theme";
const DARK_QUERY = "(prefers-color-scheme: dark)";

export function parsePreference(value: string | null): ThemePreference {
  return value === "light" || value === "dark" ? value : "system";
}

export function readPreference(): ThemePreference {
  try {
    return parsePreference(localStorage.getItem(THEME_KEY));
  } catch {
    return "system";
  }
}

export function systemTheme(): ResolvedTheme {
  return typeof matchMedia === "function" && !matchMedia(DARK_QUERY).matches
    ? "light"
    : "dark";
}

export function resolveTheme(pref: ThemePreference): ResolvedTheme {
  return pref === "system" ? systemTheme() : pref;
}

export function applyTheme(pref: ThemePreference): void {
  document.documentElement.dataset.theme = resolveTheme(pref);
}

/** Persist the choice and apply it here; other windows follow via the `storage` event. */
export function setPreference(pref: ThemePreference): void {
  try {
    localStorage.setItem(THEME_KEY, pref);
  } catch {
    // Storage unavailable: the choice still applies for this session.
  }
  applyTheme(pref);
}

/**
 * Apply the stored theme and keep it in sync with OS changes and with
 * changes made in other windows. Returns a cleanup function.
 */
export function initTheme(): () => void {
  applyTheme(readPreference());
  const mq = typeof matchMedia === "function" ? matchMedia(DARK_QUERY) : null;
  const onSystem = () => applyTheme(readPreference());
  const onStorage = (e: StorageEvent) => {
    if (e.key === THEME_KEY || e.key === null) applyTheme(readPreference());
  };
  mq?.addEventListener("change", onSystem);
  window.addEventListener("storage", onStorage);
  return () => {
    mq?.removeEventListener("change", onSystem);
    window.removeEventListener("storage", onStorage);
  };
}

export function useThemePreference(): [
  ThemePreference,
  (pref: ThemePreference) => void,
] {
  const [pref, setPref] = useState(readPreference);
  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key === THEME_KEY || e.key === null) setPref(readPreference());
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);
  return [
    pref,
    (next) => {
      setPreference(next);
      setPref(next);
    },
  ];
}
