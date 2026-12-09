<template>
  <div class="log-viewer">
    <div class="log-toolbar">
      <v-select v-model="level" :items="levelOptions" density="compact" variant="outlined" hide-details
        :label="$t('级别')" class="log-level-filter" />
      <v-text-field v-model="keyword" density="compact" variant="outlined" hide-details clearable
        :placeholder="$t('搜索内容或模块')" prepend-inner-icon="mdi-magnify" class="log-search" />
      <v-switch v-model="autoScroll" color="primary" density="compact" hide-details :label="$t('自动滚动')" class="log-switch" />
      <v-btn size="small" variant="text" :prepend-icon="paused ? 'mdi-play' : 'mdi-pause'"
        @click="emit('update:paused', !paused)">{{ paused ? $t('继续') : $t('暂停') }}</v-btn>
      <v-btn size="small" variant="text" prepend-icon="mdi-content-copy" :disabled="!visibleEntries.length"
        @click="copyVisible">{{ $t('复制') }}</v-btn>
      <v-btn size="small" variant="text" prepend-icon="mdi-broom" :disabled="!entries.length"
        @click="emit('clear')">{{ $t('清空') }}</v-btn>
    </div>

    <div ref="scroller" class="log-panel" :style="{ height }" role="log" aria-live="polite" @scroll="onScroll">
      <v-progress-linear v-if="loading" indeterminate color="primary" />
      <div v-if="error" class="log-error" role="alert">{{ error }}</div>
      <div v-if="!visibleEntries.length && !loading" class="log-empty">
        <v-icon icon="mdi-text-box-search-outline" size="34" class="mb-2" />
        <div>{{ emptyText }}</div>
      </div>
      <div v-for="entry in visibleEntries" :key="entry.seq" class="log-line" :class="`is-${entry.level}`">
        <span class="log-time">{{ logTime(entry.at) }}</span>
        <span class="log-level">{{ entry.level.toUpperCase() }}</span>
        <span class="log-body">
          <span class="log-target">{{ entry.target }}</span>
          {{ entry.message }}
        </span>
      </div>
    </div>

    <div class="log-meta">
      <slot name="meta" />
    </div>

    <v-snackbar v-model="copied" timeout="1500" color="success" location="bottom">{{ $t('已复制日志') }}</v-snackbar>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import type { AgentLogEntry, AgentLogLevel } from '@/types'
import { formatDateTime } from '@/utils/format'
import { i18n } from '@/i18n'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const props = withDefaults(defineProps<{
  entries: AgentLogEntry[]
  loading?: boolean
  error?: string
  paused?: boolean
  emptyText?: string
  height?: string
}>(), {
  loading: false,
  error: '',
  paused: false,
  emptyText: i18n.global.t('还没有日志。'),
  height: 'clamp(240px, 52vh, 560px)',
})

const emit = defineEmits<{
  (event: 'update:paused', value: boolean): void
  (event: 'clear'): void
}>()

const level = ref<'all' | 'info' | 'warn' | 'error'>('all')
const keyword = ref('')
const autoScroll = ref(true)
const copied = ref(false)
const scroller = ref<HTMLElement | null>(null)

const levelOptions = computed(() => [
  { title: t('全部'), value: 'all' },
  { title: t('信息及以上'), value: 'info' },
  { title: t('警告及以上'), value: 'warn' },
  { title: t('仅错误'), value: 'error' },
])

const severity: Record<AgentLogLevel, number> = { trace: 0, debug: 1, info: 2, warn: 3, error: 4 }
const minimum = computed(() => (level.value === 'all' ? 0 : severity[level.value]))

const visibleEntries = computed(() => {
  const query = keyword.value.trim().toLowerCase()
  return props.entries.filter(entry => {
    if (severity[entry.level] < minimum.value) return false
    if (!query) return true
    return entry.message.toLowerCase().includes(query) || entry.target.toLowerCase().includes(query)
  })
})

watch(autoScroll, async (enabled) => {
  if (!enabled) return
  await nextTick()
  scrollToEnd()
})

watch(() => visibleEntries.value.length, async () => {
  if (!autoScroll.value) return
  await nextTick()
  scrollToEnd()
})

function scrollToEnd() {
  const element = scroller.value
  if (element) element.scrollTop = element.scrollHeight
}

// Scrolling up is an explicit "I am reading" signal; stop yanking the view
// back until the reader returns to the bottom.
function onScroll() {
  const element = scroller.value
  if (!element) return
  autoScroll.value = element.scrollHeight - element.scrollTop - element.clientHeight < 24
}

/// Shared format (`2026/12/02 15:39:07`) so a log line reads exactly like the
/// same instant elsewhere in the console.
function logTime(at: string) {
  return formatDateTime(at)
}

async function copyVisible() {
  const text = visibleEntries.value
    .map(entry => `${logTime(entry.at)} ${entry.level.toUpperCase()} ${entry.target} ${entry.message}`)
    .join('\n')
  try {
    await navigator.clipboard.writeText(text)
    copied.value = true
  } catch {
    // Clipboard access can be denied; the lines stay selectable.
  }
}
</script>

<style scoped>
.log-toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 12px;
  padding-bottom: 12px;
}

.log-level-filter {
  max-width: 150px;
  flex: 0 1 150px;
}

.log-search {
  max-width: 240px;
  flex: 1 1 180px;
}

.log-switch {
  flex: 0 0 auto;
}

.log-panel {
  overflow: auto;
  padding: 10px 12px;
  border: 1px solid var(--app-border);
  border-radius: 10px;
  background: var(--app-code-bg);
  font-family: 'JetBrains Mono', 'SFMono-Regular', ui-monospace, 'Cascadia Code', Menlo, Consolas, monospace;
  font-size: 0.78rem;
  line-height: 1.6;
}

.log-line {
  display: grid;
  /* The timestamp widens with `datetime`; letting the track size itself keeps
     the last digit from wrapping onto its own line. */
  grid-template-columns: max-content 52px minmax(0, 1fr);
  gap: 8px;
  padding: 1px 4px;
  border-left: 2px solid transparent;
  border-radius: 4px;
}

.log-line:hover {
  background: var(--app-hover);
}

.log-time {
  color: var(--app-faint);
  font-variant-numeric: tabular-nums;
  /* A timestamp is one token: never break it across lines. */
  white-space: nowrap;
}

.log-level {
  font-size: 0.7rem;
  letter-spacing: 0.04em;
  color: var(--app-muted);
}

.log-body {
  white-space: pre-wrap;
  word-break: break-word;
}

.log-target {
  margin-right: 6px;
  color: var(--app-faint);
}

.is-warn {
  border-left-color: rgb(var(--v-theme-warning));
}

.is-warn .log-level {
  color: rgb(var(--v-theme-warning));
}

.is-error {
  border-left-color: rgb(var(--v-theme-error));
}

.is-error .log-level {
  color: rgb(var(--v-theme-error));
}

.is-info .log-level {
  color: rgb(var(--v-theme-info));
}

.log-error {
  margin-bottom: 8px;
  padding: 6px 8px;
  border-radius: 6px;
  color: rgb(var(--v-theme-warning));
  font-family: Roboto, sans-serif;
  font-size: 0.8rem;
}

.log-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  min-height: 180px;
  text-align: center;
  color: var(--app-muted);
  font-family: Roboto, sans-serif;
  font-size: 0.85rem;
}

.log-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 14px;
  padding-top: 10px;
  font-size: 0.75rem;
  color: var(--app-muted);
}

@media (max-width: 599.98px) {
  .log-line {
    /* The date makes the timestamp wider than the old fixed 72px track; the
       level badge is the cheapest thing to give up on a phone, since the
       stream name and the colour already carry the same information. */
    grid-template-columns: max-content minmax(0, 1fr);
    gap: 6px;
    font-size: 0.72rem;
  }

  .log-time {
    font-size: 0.68rem;
  }

  .log-level {
    display: none;
  }
}
</style>
