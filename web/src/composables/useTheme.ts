import { i18n } from '@/i18n'
import { computed, ref, watch } from 'vue'
import { useTheme } from 'vuetify'

import {
  applyDocumentTheme,
  isThemeMode,
  prefersDarkScheme,
  readStoredThemeMode,
  resolveTheme,
  storeThemeMode,
  THEME_STORAGE_KEY,
  VUETIFY_THEME_NAMES,
  type ResolvedTheme,
  type ThemeMode,
} from '@/theme'

export interface ThemeModeOption {
  value: ThemeMode
  label: string
  icon: string
}

export const THEME_MODE_OPTIONS: ThemeModeOption[] = [
  { value: 'light', label: '浅色', icon: 'mdi-weather-sunny' },
  { value: 'dark', label: '深色', icon: 'mdi-weather-night' },
  { value: 'auto', label: '跟随系统', icon: 'mdi-theme-light-dark' },
]

// Shared across components: a single source of truth for the whole app.
const mode = ref<ThemeMode>(readStoredThemeMode())
const systemDark = ref(prefersDarkScheme())

const resolved = computed<ResolvedTheme>(() => resolveTheme(mode.value, systemDark.value))

const mediaQuery = window.matchMedia('(prefers-color-scheme: dark)')
mediaQuery.addEventListener('change', (event) => {
  systemDark.value = event.matches
})

// Keep multiple open tabs in sync when the preference changes elsewhere.
window.addEventListener('storage', (event) => {
  if (event.key === THEME_STORAGE_KEY && isThemeMode(event.newValue)) {
    mode.value = event.newValue
  }
})

/**
 * Wire the shared theme state to Vuetify and the document. Call once from the
 * app shell; every caller shares the same mode.
 */
export function useAppTheme() {
  const vuetifyTheme = useTheme()

  watch(
    resolved,
    (value) => {
      vuetifyTheme.change(VUETIFY_THEME_NAMES[value])
      applyDocumentTheme(value)
    },
    { immediate: true },
  )

  function setMode(next: ThemeMode): void {
    mode.value = next
    storeThemeMode(next)
  }

  const options = computed(() => THEME_MODE_OPTIONS.map(option => ({
    ...option,
    label: i18n.global.t(option.label),
  })))

  return {
    mode,
    resolved,
    systemDark,
    options,
    setMode,
  }
}
