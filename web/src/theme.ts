/**
 * Theme primitives shared by the Vuetify plugin, the app shell and the
 * pre-mount script in `index.html`.
 *
 * Keep this module free of Vue/Vuetify imports so it can be evaluated while
 * the app boots (and mirrored by the inline script that avoids a theme flash).
 */

export type ThemeMode = 'light' | 'dark' | 'auto'
export type ResolvedTheme = 'light' | 'dark'

export const THEME_STORAGE_KEY = 'crabscheduler.theme'

/** Vuetify theme names keyed by the resolved appearance. */
export const VUETIFY_THEME_NAMES: Record<ResolvedTheme, string> = {
  light: 'crabLight',
  dark: 'crabDark',
}

const THEME_COLORS: Record<ResolvedTheme, string> = {
  light: '#f6f7fb',
  dark: '#0b0d12',
}

export function isThemeMode(value: unknown): value is ThemeMode {
  return value === 'light' || value === 'dark' || value === 'auto'
}

export function readStoredThemeMode(): ThemeMode {
  try {
    const stored = window.localStorage.getItem(THEME_STORAGE_KEY)
    return isThemeMode(stored) ? stored : 'auto'
  } catch {
    // Storage can be unavailable (private mode, disabled cookies); default to auto.
    return 'auto'
  }
}

export function storeThemeMode(mode: ThemeMode): void {
  try {
    window.localStorage.setItem(THEME_STORAGE_KEY, mode)
  } catch {
    // Persisting the preference is best-effort only.
  }
}

export function prefersDarkScheme(): boolean {
  return window.matchMedia('(prefers-color-scheme: dark)').matches
}

export function resolveTheme(mode: ThemeMode, systemDark: boolean): ResolvedTheme {
  if (mode === 'auto') return systemDark ? 'dark' : 'light'
  return mode
}

/** Reflect the resolved appearance on `<html>` so CSS tokens and the browser UI follow. */
export function applyDocumentTheme(resolved: ResolvedTheme): void {
  const root = document.documentElement
  root.dataset.theme = resolved
  root.style.colorScheme = resolved

  const meta = document.querySelector('meta[name="theme-color"]')
  if (meta) meta.setAttribute('content', THEME_COLORS[resolved])
}
