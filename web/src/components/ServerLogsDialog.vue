<template>
  <v-dialog v-model="open" max-width="1000" :fullscreen="xs" aria-labelledby="server-logs-title">
    <v-card>
      <v-card-title class="d-flex align-center ga-2 pt-4 px-4 px-sm-6">
        <v-icon icon="mdi-console" color="primary" />
        <span id="server-logs-title" class="text-truncate">{{ $t('服务端日志') }} · {{ node?.name || $t('当前实例') }}</span>
        <v-chip :color="status.color" size="x-small" variant="tonal" label>{{ status.text }}</v-chip>
        <v-spacer />
        <v-btn icon="mdi-close" variant="text" size="small" :aria-label="$t('关闭服务端日志')" @click="open = false" />
      </v-card-title>

      <v-card-subtitle class="px-4 px-sm-6 pb-1">
        <span class="mono">{{ bind }}</span>
        <template v-if="startedAt">
          <span class="mx-2">·</span>{{ $t('启动于') }} {{ formatDateTime(startedAt) }}
        </template>
        <template v-if="node">
          <span class="mx-2">·</span>v{{ node.version }}
        </template>
      </v-card-subtitle>

      <v-card-text class="px-4 px-sm-6 pt-2 pb-1">
        <LogViewer :entries="entries" :loading="loading" :error="error" v-model:paused="paused"
          height="clamp(320px, 56vh, 640px)" :empty-text="$t('还没有日志。')" @clear="clear">
          <template #meta>
            <span>{{ entries.length }} 行 · 保留最近 2000 行</span>
            <span v-if="dropped > 0" class="text-warning">部分较早日志已被覆盖（{{ dropped }} 行）</span>
            <span>{{ $t('仅存于内存，服务端重启后清空') }}</span>
          </template>
        </LogViewer>
        <p class="text-caption text-medium-emphasis mt-3 mb-0">{{ $t('控制平面进程自身的运行日志，每 2 秒增量拉取，不落库；stdout 仍是持久记录。多实例部署时请以上方监听地址区分。') }}</p>
      </v-card-text>

      <v-card-actions class="px-4 px-sm-6 pb-4">
        <v-spacer />
        <v-btn variant="text" @click="open = false">{{ $t('关闭') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useDisplay } from 'vuetify'

import { logsApi } from '@/api'
import LogViewer from '@/components/LogViewer.vue'
import { useLogFeed } from '@/composables/useLogFeed'
import type { AgentLogEntry, ServerNodeOverview } from '@/types'
import { formatDateTime } from '@/utils/format'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const props = defineProps<{
  modelValue: boolean
  node?: ServerNodeOverview | null
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
}>()

const { xs } = useDisplay()

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

const bind = ref('')
const startedAt = ref('')

const feed = useLogFeed<AgentLogEntry>(async (after, limit) => {
  const page = await logsApi.server(after, limit)
  bind.value = page.bind
  startedAt.value = page.startedAt
  return page
})
const { entries, loading, error, paused, dropped, clear, start, stop } = feed

const status = computed(() => {
  if (paused.value) return { text: t('已暂停'), color: 'warning' }
  if (error.value) return { text: t('连接中断'), color: 'error' }
  return { text: t('实时'), color: 'success' }
})

watch(open, (visible) => {
  if (visible) start()
  else stop()
}, { immediate: true })
</script>

<style scoped>
#server-logs-title {
  min-width: 0;
}
</style>
