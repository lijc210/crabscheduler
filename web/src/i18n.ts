import { createI18n } from 'vue-i18n'

import { LOCALE_LABELS, messages, type AppLocale } from '@/locales'

export const i18n = createI18n({
  legacy: false,
  locale: 'zh-CN' as AppLocale,
  fallbackLocale: 'zh-CN' as AppLocale,
  messages,
  globalInjection: true,
  missingWarn: false,
  fallbackWarn: false,
})

export const localeOptions = (Object.keys(LOCALE_LABELS) as AppLocale[]).map((value) => ({
  value,
  label: LOCALE_LABELS[value],
}))
