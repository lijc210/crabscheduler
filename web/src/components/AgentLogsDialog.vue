<template>
  <v-dialog v-model="open" max-width="980" :fullscreen="xs" aria-labelledby="agent-logs-title">
    <v-card v-if="agent">
      <v-card-title class="d-flex align-center ga-2 pt-4 px-4 px-sm-6">
        <v-icon icon="mdi-console-line" color="primary" />
        <span id="agent-logs-title" class="text-truncate">{{ $t('节点日志') }} · {{ agent.name }}</span>
        <v-chip :color="status.color" size="x-small" variant="tonal" label>{{ status.text }}</v-chip>
        <v-spacer />
        <v-btn icon="mdi-close" variant="text" size="small" :aria-label="$t('关闭节点日志')" @click="open = false" />
      </v-card-title>

      <v-card-subtitle class="px-4 px-sm-6 pb-1">
        <span class="mono">{{ agent.hostname }}</span>
        <span class="mx-2">·</span>{{ $t('节点自身运行日志，仅在打开本面板时推送') }}</v-card-subtitle>

      <v-card-text class="px-4 px-sm-6 pt-2 pb-1">
        <LogViewer :entries="entries" :loading="loading" :error="error" v-model:paused="paused"
          :empty-text="emptyText" @clear="clear">
          <template #meta>
            <span>{{ entries.length }} {{ $t('行') }} · {{ $t('保留最近 500 行') }}</span>
            <span v-if="dropped > 0" class="text-warning">{{ $t('部分较早日志已被覆盖（') }} {{ dropped }} {{ $t(' 行）') }}</span>
            <span :title="$t('仅在新日志到达时更新')">{{ $t('最近接收：') }} {{ receivedText }}</span>
            <span>{{ $t('服务端重启后清空') }}</span>
          </template>
        </LogViewer>
        <p class="text-caption text-medium-emphasis mt-3 mb-0">{{ $t('面板每 2 秒增量读取；打开期间节点通过独立通道约 1 秒推送一次，关闭后自动停止。暂停后面板停止读取，推送会在约 15 秒后自动停止。') }}</p>
      </v-card-text>

      <v-card-actions class="px-4 px-sm-6 pb-4">
        <v-spacer />
        <v-btn variant="text" @click="open = false">{{ $t('关闭') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'
import { useDisplay } from 'vuetify'

import { agentsApi } from '@/api'
import { useLogFeed } from '@/composables/useLogFeed'
import type { AgentLogEntry, AgentOverview } from '@/types'
import { formatRelative } from '@/utils/format'

import LogViewer from './LogViewer.vue'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const props = defineProps<{
  modelValue: boolean
  agent: AgentOverview | null
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
}>()

const { xs } = useDisplay()

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

const feed = useLogFeed<AgentLogEntry>((after, limit) =>
  agentsApi.logs(props.agent?.id ?? '', after, limit))
const { entries, loading, error, paused, dropped, receivedAt, clear, start, stop } = feed

const now = ref(Date.now())
const receivedText = computed(() => {
  now.value // re-render the relative time every few seconds
  return receivedAt.value ? formatRelative(receivedAt.value) : '—'
})

const status = computed(() => {
  if (paused.value) return { text: t('已暂停'), color: 'warning' }
  if (error.value) return { text: t('连接中断'), color: 'error' }
  if (props.agent?.status === 'offline') return { text: t('节点离线'), color: 'grey' }
  return { text: t('实时'), color: 'success' }
})

const emptyText = computed(() => {
  if (props.agent?.status === 'offline') return t('节点离线，暂时收不到日志。')
  return t('还没有收到日志。打开面板后节点会推送最近的运行日志，通常 1~2 秒内出现。')
})

let ticker: number | undefined

// Closing the panel drops the node's stream right away; the server also
// expires the subscription on its own if this request never arrives.
function releaseStream() {
  const id = props.agent?.id
  if (!id) return
  agentsApi.unwatchLogs(id).catch(() => {})
}

watch([open, () => props.agent?.id], ([visible]) => {
  window.clearInterval(ticker)
  ticker = undefined
  if (!visible || !props.agent) {
    releaseStream()
    stop()
    return
  }
  start()
  ticker = window.setInterval(() => { now.value = Date.now() }, 5_000)
}, { immediate: true })

onUnmounted(() => {
  window.clearInterval(ticker)
  if (feed.running.value) releaseStream()
})
</script>

<style scoped>
#agent-logs-title {
  min-width: 0;
}
</style>
