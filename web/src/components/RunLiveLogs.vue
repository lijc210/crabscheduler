<template>
  <div>
    <v-alert v-if="!viewable" type="info" variant="tonal" density="compact" class="mb-3">
      {{ idleHint }}
    </v-alert>
    <v-alert v-else-if="closed" type="info" variant="tonal" density="compact" class="mb-3">{{ $t('执行已结束，实时日志已丢弃。完整输出请切换到「输出」页签查看归档内容。') }}</v-alert>

    <LogViewer :entries="lines" :loading="loading" :error="error" v-model:paused="paused"
      height="clamp(240px, 46vh, 520px)" :empty-text="emptyText" @clear="entries = []">
      <template #meta>
        <span>{{ lines.length }} {{ $t('行') }} · {{ $t('stderr 以红色显示') }}</span>
        <span v-if="dropped > 0" class="text-warning">{{ $t('执行端丢弃了') }} {{ dropped }} {{ $t('行') }}</span>
        <span v-if="viewable && !closed">{{ $t('仅在打开本页签时推送，结束后立即丢弃') }}</span>
      </template>
    </LogViewer>

    <p class="text-caption text-medium-emphasis mt-3 mb-0">{{ $t('实时日志不落库，也不影响「输出」页签里的归档结果；节点回传结果后这些行会被立即清空。') }}</p>
  </div>
</template>

<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'

import { runsApi } from '@/api'
import LogViewer from '@/components/LogViewer.vue'
import type { AgentLogEntry, JobRun, RunLogEntry } from '@/types'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const props = defineProps<{
  run: JobRun
  /** The live tab is selected and the dialog is open. */
  active: boolean
}>()

const entries = ref<RunLogEntry[]>([])
/// The run's own status; it changes from queued to running while the tab is open.
const status = ref(props.run.status)
const running = ref(false)
const closed = ref(false)
const dropped = ref(0)
const loading = ref(false)
const error = ref('')
const paused = ref(false)

let timer: number | undefined
let pulling = false
let watching = false
let lastSeq = 0

/** Only a running execution produces live output. */
const viewable = computed(() => status.value === 'running' || running.value)

const idleHint = computed(() => {
  if (status.value === 'queued') return t('该执行还在排队，节点开始执行后会自动开始接收实时日志。')
  if (status.value === 'running') return t('等待节点开始输出…')
  return t('该执行已结束。实时日志不保留，请切换到「输出」页签查看归档内容。')
})

const emptyText = computed(() => {
  if (status.value === 'queued') return t('排队中，暂无输出。')
  if (closed.value) return t('实时日志已丢弃。')
  return t('等待节点输出…（每 1 秒拉取一次）')
})

/** The viewer speaks in levels; stdout is informational, stderr stands out. */
const lines = computed<AgentLogEntry[]>(() => entries.value.map(entry => ({
  seq: entry.seq,
  at: entry.at,
  level: entry.stream === 'stderr' ? 'error' : 'info',
  target: entry.stream,
  message: entry.text,
})))

function stopTimer() {
  if (timer !== undefined) {
    window.clearInterval(timer)
    timer = undefined
  }
}

async function pull(reset: boolean) {
  if (pulling || !watching) return
  pulling = true
  try {
    const page = await runsApi.logs(props.run.id, reset ? 0 : lastSeq)
    if (!watching) return
    if (reset) {
      entries.value = page.entries
      lastSeq = page.entries.at(-1)?.seq ?? page.latestSeq
    } else if (page.entries.length) {
      entries.value = [...entries.value, ...page.entries].slice(-2_000)
      lastSeq = page.entries[page.entries.length - 1].seq
    }
    dropped.value = page.dropped
    running.value = page.running
    error.value = ''
    if (!page.running) {
      closed.value = true
      stopTimer()
    }
  } catch (err) {
    if (watching) error.value = err instanceof Error ? err.message : String(err)
  } finally {
    pulling = false
    loading.value = false
  }
}

let waitTimer: number | undefined

/** Queued runs have no stream yet; watch for them to start. */
function startWaiting() {
  stopWaiting()
  waitTimer = window.setInterval(async () => {
    if (document.hidden) return
    try {
      const latest = await runsApi.get(props.run.id)
      status.value = latest.status
      if (latest.status === 'running') {
        stopWaiting()
        start()
      } else if (latest.status !== 'queued') {
        stopWaiting()
      }
    } catch {
      // Keep waiting; the next tick retries.
    }
  }, 2_000)
}

function stopWaiting() {
  if (waitTimer !== undefined) {
    window.clearInterval(waitTimer)
    waitTimer = undefined
  }
}

function start() {
  stop()
  watching = true
  entries.value = []
  lastSeq = 0
  dropped.value = 0
  closed.value = false
  error.value = ''
  paused.value = false
  loading.value = true
  void pull(true)
  timer = window.setInterval(() => {
    if (!paused.value && !document.hidden) void pull(false)
  }, 1_000)
}

function stop() {
  watching = false
  stopTimer()
}

watch(
  [() => props.active, () => props.run.id, () => props.run.status],
  ([active]) => {
    status.value = props.run.status
    // Reading is what opens the node's stream, so only poll while visible.
    if (!active) {
      stop()
      stopWaiting()
    } else if (status.value === 'running') {
      stopWaiting()
      start()
    } else if (status.value === 'queued') {
      startWaiting()
    } else {
      stopWaiting()
      stop()
    }
  },
  { immediate: true },
)

onUnmounted(() => {
  stop()
  stopWaiting()
})
</script>
