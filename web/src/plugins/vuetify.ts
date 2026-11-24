import '@mdi/font/css/materialdesignicons.css'
import 'vuetify/styles'

import { createVuetify } from 'vuetify'
import { aliases, mdi } from 'vuetify/iconsets/mdi'

import { prefersDarkScheme, readStoredThemeMode, resolveTheme, VUETIFY_THEME_NAMES } from '@/theme'

const initialTheme = VUETIFY_THEME_NAMES[resolveTheme(readStoredThemeMode(), prefersDarkScheme())]

/**
 * Crab-flavoured theme pair. Kept in one place so the app can be re-skinned
 * without touching components. `crabLight`/`crabDark` are selected at runtime
 * by `useAppTheme`.
 */
export const vuetify = createVuetify({
  icons: {
    defaultSet: 'mdi',
    aliases,
    sets: { mdi },
  },
  theme: {
    defaultTheme: initialTheme,
    themes: {
      crabDark: {
        dark: true,
        colors: {
          background: '#0b0d12',
          surface: '#12151c',
          'surface-bright': '#1a1f29',
          'surface-variant': '#232936',
          'on-surface-variant': '#a3aab8',
          primary: '#f97316',
          'primary-darken-1': '#ea580c',
          secondary: '#38bdf8',
          success: '#22c55e',
          warning: '#f59e0b',
          error: '#f43f5e',
          info: '#38bdf8',
        },
      },
      crabLight: {
        dark: false,
        colors: {
          background: '#f6f7fb',
          surface: '#ffffff',
          'surface-bright': '#ffffff',
          'surface-variant': '#e8ebf2',
          'on-surface-variant': '#5b6472',
          primary: '#ea580c',
          'primary-darken-1': '#c2410c',
          secondary: '#0284c7',
          success: '#16a34a',
          warning: '#d97706',
          error: '#e11d48',
          info: '#0284c7',
        },
      },
    },
  },
  defaults: {
    VCard: {
      rounded: 'lg',
    },
    VBtn: {
      rounded: 'lg',
    },
    VTextField: {
      variant: 'outlined',
      density: 'comfortable',
      color: 'primary',
    },
    VTextarea: {
      variant: 'outlined',
      density: 'comfortable',
      color: 'primary',
    },
    VSelect: {
      variant: 'outlined',
      density: 'comfortable',
      color: 'primary',
    },
    VChip: {
      rounded: 'lg',
    },
  },
})
