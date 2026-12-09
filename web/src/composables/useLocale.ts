import { computed, ref } from 'vue'

import { i18n } from '@/i18n'
import {
  detectBrowserLocale,
  isAppLocale,
  LOCALE_STORAGE_KEY,
  readStoredLocale,
  storeLocale,
  type AppLocale,
} from '@/locales'

// Shared across components: a single source of truth for the whole app.
const locale = ref<AppLocale>(readStoredLocale() ?? detectBrowserLocale())

function applyLocale(next: AppLocale): void {
  if (!isAppLocale(next)) return
  locale.value = next
  i18n.global.locale.value = next
  document.documentElement.lang = next
  storeLocale(next)
}

applyLocale(locale.value)

// Keep multiple open tabs in sync when the preference changes elsewhere.
window.addEventListener('storage', (event) => {
  if (event.key === LOCALE_STORAGE_KEY && isAppLocale(event.newValue)) {
    applyLocale(event.newValue)
  }
})

export function useAppLocale() {
  const current = computed(() => locale.value)

  return {
    locale: current,
    setLocale: applyLocale,
  }
}
