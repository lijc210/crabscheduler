import { fileURLToPath, URL } from 'node:url'

import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'
import vuetify from 'vite-plugin-vuetify'

export default defineConfig({
  plugins: [vue(), vuetify({ autoImport: true })],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  server: {
    port: 5173,
    proxy: {
      // The control plane serves the API under /api/v1.
      '/api': {
        target: 'http://127.0.0.1:8080',
        changeOrigin: false,
      },
    },
  },
  build: {
    outDir: 'dist',
    sourcemap: false,
    rollupOptions: {
      output: {
        // vue-i18n plus the (large) English dictionary are only needed by the
        // language switcher. Keeping them out of the entry chunk avoids the
        // 500 kB warning and lets the browser cache translations separately.
        manualChunks(id) {
          if (
            id.includes('/node_modules/vue-i18n/') ||
            id.includes('/node_modules/@intlify/') ||
            id.includes('/src/i18n.ts') ||
            id.includes('/src/locales/')
          ) {
            return 'i18n'
          }
        },
      },
    },
  },
})
