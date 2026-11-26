import { onMounted, onUnmounted, watch } from 'vue'

import { usePagePreference, type PreferencePage } from './usePagePreference'

export const refreshIntervalOptions = [
  { title: '5 秒', value: 5 },
  { title: '10 秒', value: 10 },
  { title: '30 秒', value: 30 },
  { title: '1 分钟', value: 60 },
  { title: '10 分钟', value: 600 },
]

const refreshIntervals = refreshIntervalOptions.map(option => option.value)

export function useAutoRefresh(page: PreferencePage, load: () => Promise<void>, canRefresh: () => boolean) {
  const refreshSecs = usePagePreference(page, 'refreshSecs', 30, refreshIntervals)
  let timer: number | undefined

  function schedule() {
    window.clearInterval(timer)
    timer = window.setInterval(() => {
      if (canRefresh()) void load()
    }, refreshSecs.value * 1000)
  }

  watch(refreshSecs, schedule)
  onMounted(() => {
    void load()
    schedule()
  })
  onUnmounted(() => window.clearInterval(timer))

  return refreshSecs
}
