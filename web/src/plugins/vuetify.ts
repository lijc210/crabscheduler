import '@mdi/font/css/materialdesignicons.css'
import 'vuetify/styles'

import { createVuetify } from 'vuetify'
import { aliases, mdi } from 'vuetify/iconsets/mdi'

/**
 * Crab-flavoured dark theme. Kept in one place so the app can be re-skinned
 * without touching components.
 */
export const vuetify = createVuetify({
  icons: {
    defaultSet: 'mdi',
    aliases,
    sets: { mdi },
  },
  theme: {
    defaultTheme: 'crabDark',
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