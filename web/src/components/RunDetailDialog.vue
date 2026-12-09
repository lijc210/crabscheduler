<template>
  <v-dialog v-model="open" max-width="880" :fullscreen="xs" scrollable aria-labelledby="run-detail-title">
    <v-card v-if="run">
      <v-card-title class="run-detail-header d-flex align-center ga-2 ga-sm-3 pt-4 pt-sm-5 px-4 px-sm-6">
        <v-icon icon="mdi-history" color="primary" class="d-none d-sm-inline-flex" />
        <span id="run-detail-title">{{ $t('执行详情') }}</span>
        <StatusChip :status="run.status" />
        <v-spacer />
        <v-btn
          icon="mdi-content-copy"
          variant="text"
          size="small"
          :aria-label="$t('复制输出')"
          :disabled="!run.output"
          @click="copyOutput(run.output)"
        />
        <v-btn icon="mdi-close" variant="text" size="small" :aria-label="$t('关闭执行详情')" @click="open = false" />
      </v-card-title>

      <v-card-text class="px-4 px-sm-6 break-anywhere">
        <v-alert
          v-if="run.error"
          type="error"
          variant="tonal"
          density="compact"
          class="mb-4"
        >
          {{ run.error }}
        </v-alert>

        <v-row dense class="mb-2">
          <v-col cols="12" md="6">
            <div class="detail-label">{{ $t('任务') }}</div>
            <div class="detail-value">
              <router-link
                v-if="run.jobId"
                :to="`/jobs/${run.jobId}`"
                class="text-decoration-none"
                @click="open = false"
              >
                {{ run.jobName ?? run.jobId }}
              </router-link>
            </div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">{{ $t('触发方式') }}</div>
            <div class="detail-value">{{ triggerLabel(run.trigger) }}</div>
          </v-col>
          <v-col v-if="run.attempt > 1" cols="12" md="6">
            <div class="detail-label">{{ $t('尝试次数') }}</div>
            <div class="detail-value">{{ $t('第') }} {{ run.attempt }} {{ $t('次') }}</div>
          </v-col>
          <v-col v-if="run.retryAt" cols="12" md="6">
            <div class="detail-label">{{ $t('下次重试') }}</div>
            <div class="detail-value">{{ formatDateTime(run.retryAt) }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">{{ $t('执行 ID') }}</div>
            <div class="detail-value mono">{{ run.id }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">{{ $t('节点') }}</div>
            <div class="detail-value" :title="agentId ?? undefined">{{ agentLabel }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">{{ $t('入队时间') }}</div>
            <div class="detail-value">{{ formatDateTime(run.queuedAt) }}</div>
          </v-col>
          <v-col v-if="run.scriptCommit" cols="12" md="6">
            <div class="detail-label">{{ $t('脚本版本') }}</div>
            <div class="detail-value mono" :title="run.scriptCommit">{{ run.scriptCommit.slice(0, 12) }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">{{ $t('开始 / 结束') }}</div>
            <div class="detail-value">
              {{ formatDateTime(run.startedAt) }} → {{ formatDateTime(run.finishedAt) }}
            </div>
          </v-col>
          <v-col cols="6" md="6">
            <div class="detail-label">{{ $t('耗时') }}</div>
            <div class="detail-value">{{ formatDuration(run.durationMs) }}</div>
          </v-col>
          <v-col cols="6" md="6">
            <div class="detail-label">{{ $t('退出码') }}</div>
            <div class="detail-value mono">{{ run.exitCode ?? '—' }}</div>
          </v-col>
        </v-row>

        <v-tabs v-model="tab" color="primary" density="compact" class="mb-3" :aria-label="$t('执行详情视图')">
          <v-tab value="output">{{ $t('输出') }}</v-tab>
          <v-tab value="live">{{ $t('实时') }}</v-tab>
        </v-tabs>

        <v-window v-model="tab">
          <v-window-item value="output">
            <div class="detail-label mb-2">{{ $t('标准输出 (stdout)') }}</div>
            <v-progress-linear v-if="loading" indeterminate color="primary" :aria-label="$t('正在读取执行日志')" />
            <v-alert v-else-if="loadError" type="error" variant="tonal" role="alert">
              {{ $t('无法读取执行日志：') }} {{ loadError }}
              <v-btn variant="text" @click="reloadKey++">{{ $t('重试') }}</v-btn>
            </v-alert>
            <template v-else>
              <pre class="code-block">{{ run.output || $t('（无输出）') }}</pre>
              <template v-if="run.stderr">
                <div class="d-flex align-center justify-space-between ga-2 mt-4">
                  <div class="detail-label">{{ $t('标准错误 (stderr)') }}</div>
                  <v-btn icon="mdi-content-copy" variant="text" size="small" :aria-label="$t('复制标准错误')"
                    @click="copyOutput(run.stderr)" />
                </div>
                <pre class="code-block">{{ run.stderr }}</pre>
              </template>
            </template>
          </v-window-item>

          <v-window-item value="live">
            <RunLiveLogs v-if="run" :run="run" :active="tab === 'live' && open" />
          </v-window-item>
        </v-window>
      </v-card-text>

      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" @click="open = false">{{ $t('关闭') }}</v-btn>
      </v-card-actions>
    </v-card>

    <v-snackbar v-model="copied" timeout="1500" color="success" location="bottom">{{ $t('已复制输出') }}</v-snackbar>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useDisplay } from 'vuetify'

import { agentsApi, runsApi } from '@/api'
import type { AgentOverview, JobRun } from '@/types'
import { formatDateTime, formatDuration, triggerLabel } from '@/utils/format'

import RunLiveLogs from './RunLiveLogs.vue'
import StatusChip from './StatusChip.vue'

const { xs } = useDisplay()

const props = defineProps<{
  modelValue: boolean
  run: JobRun | null
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
}>()

const copied = ref(false)
/// Running executions open on the live tab; finished ones on the archive.
const tab = ref<'output' | 'live'>('output')
const detail = ref<JobRun | null>(null)
const run = computed(() => detail.value ?? props.run)
// Node names resolve lazily: the dialog only carries agent ids.
const agents = ref<AgentOverview[]>([])
const agentId = computed(() => run.value?.agentId ?? run.value?.targetAgentId ?? null)
const agentLabel = computed(() => {
  const id = agentId.value
  if (!id) return '—'
  return agents.value.find((agent) => agent.id === id)?.name ?? id.slice(0, 8)
})
onMounted(() => {
  void agentsApi.list().then(
    (list) => { agents.value = list },
    () => { agents.value = [] },
  )
})
const loading = ref(false)
const loadError = ref('')
const reloadKey = ref(0)

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

watch([open, () => props.run?.id, reloadKey], async ([visible, id], _previous, onCleanup) => {
  tab.value = visible && props.run?.status === 'running' ? 'live' : 'output'
  detail.value = null
  loadError.value = ''
  loading.value = Boolean(visible && id)
  if (!visible || !id) return
  let active = true
  onCleanup(() => { active = false })
  try {
    const result = await runsApi.get(id)
    if (active) detail.value = result
  } catch (err) {
    if (active) loadError.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (active) loading.value = false
  }
}, { immediate: true })

async function copyOutput(output: string | null) {
  if (!output) return
  try {
    await navigator.clipboard.writeText(output)
    copied.value = true
  } catch {
    // Clipboard access can be denied; the output stays selectable.
  }
}
</script>

<style scoped>
.detail-label {
  font-size: 0.72rem;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--app-faint);
  margin-bottom: 2px;
}

.detail-value {
  font-size: 0.85rem;
  margin-bottom: 10px;
  word-break: break-word;
}

@media (max-width: 599.98px) {
  .run-detail-header :deep(.v-btn) {
    min-width: 44px;
    min-height: 44px;
  }
}
</style>
