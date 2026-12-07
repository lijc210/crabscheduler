import { shallowRef, watch } from 'vue'

export type PreferencePage = 'dashboard' | 'runs' | 'workflow-runs' | 'webhook-runs' | 'agents'

// Keep preferences across route changes even when browser storage is unavailable.
const sessionValues = new Map<string, string>()

export function usePagePreference<T extends number | boolean>(
  page: PreferencePage,
  name: string,
  fallback: T,
  allowed: readonly T[],
) {
  const key = `crabscheduler.pages.${page}.${name}`
  let stored = sessionValues.get(key)
  if (stored === undefined) {
    try {
      stored = window.localStorage.getItem(key) ?? undefined
    } catch {
      // Storage is optional; fall back to the page default.
    }
  }
  const value = shallowRef<T>(allowed.find(option => String(option) === stored) ?? fallback)
  watch(value, (next) => {
    const encoded = String(next)
    sessionValues.set(key, encoded)
    try {
      window.localStorage.setItem(key, encoded)
    } catch {
      // Keep the in-memory preference if the browser refuses the write.
    }
  }, { flush: 'sync' })
  return value
}
