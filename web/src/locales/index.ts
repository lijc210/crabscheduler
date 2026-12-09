/**
 * Locale messages for the console.
 *
 * Chinese strings are used as the translation key: the zh-CN locale needs no
 * entries because vue-i18n falls back to the key itself, while the en locale
 * maps every Chinese key to its English translation.
 *
 * Keep both files in sync: every key added to `en` must be a real string that
 * appears in the UI, and every user-facing Chinese string in the UI must have
 * an entry in `en`.
 */

import en from './en'

export type AppLocale = 'zh-CN' | 'en'

export const APP_LOCALES: AppLocale[] = ['zh-CN', 'en']

export const LOCALE_STORAGE_KEY = 'crabscheduler.locale'

export const LOCALE_LABELS: Record<AppLocale, string> = {
  'zh-CN': '中文',
  en: 'English',
}

/** Path to the browser language tag, used for the initial default. */
export function detectBrowserLocale(): AppLocale {
  try {
    const nav = typeof navigator !== 'undefined' ? navigator.language : ''
    return nav.toLowerCase().startsWith('zh') ? 'zh-CN' : 'en'
  } catch {
    return 'zh-CN'
  }
}

export function isAppLocale(value: unknown): value is AppLocale {
  return value === 'zh-CN' || value === 'en'
}

export function readStoredLocale(): AppLocale | null {
  try {
    const stored = window.localStorage.getItem(LOCALE_STORAGE_KEY)
    return isAppLocale(stored) ? stored : null
  } catch {
    return null
  }
}

export function storeLocale(locale: AppLocale): void {
  try {
    window.localStorage.setItem(LOCALE_STORAGE_KEY, locale)
  } catch {
    // Persisting the preference is best-effort only.
  }
}

export const messages = {
  'zh-CN': {},
  en,
}
