<template>
  <v-dialog v-model="open" max-width="880" scrollable>
    <v-card v-if="run">
      <v-card-title class="d-flex align-center ga-3 pt-5 px-6">
        <v-icon icon="mdi-history" color="primary" />
        <span>执行详情</span>
        <StatusChip :status="run.status" />
        <v-spacer />
        <v-btn
          icon="mdi-content-copy"
          variant="text"
          size="small"
          :disabled="!run.output"
          @click="copyOutput"
        />
        <v-btn icon="mdi-close" variant="text" size="small" @click="open = false" />
      </v-card-title>

      <v-card-text class="px-6">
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
            <div class="detail-label">任务</div>
            <div class="detail-value">
              <router-link
                v-if="run.jobId"
                :to="`/jobs/${run.jobId}`"
                class="text-decoration-none"
              >
                {{ run.jobName ?? run.jobId }}
              </router-link>
            </div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">触发方式</div>
            <div class="detail-value">{{ triggerLabel(run.trigger) }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">执行 ID</div>
            <div class="detail-value mono">{{ run.id }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">节点</div>
            <div class="detail-value mono">{{ run.agentId ?? '—' }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">入队时间</div>
            <div class="detail-value">{{ formatDateTime(run.queuedAt) }}</div>
          </v-col>
          <v-col v-if="run.scriptCommit" cols="12" md="6">
            <div class="detail-label">脚本版本</div>
            <div class="detail-value mono" :title="run.scriptCommit">{{ run.scriptCommit.slice(0, 12) }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">开始 / 结束</div>
            <div class="detail-value">
              {{ formatDateTime(run.startedAt) }} → {{ formatDateTime(run.finishedAt) }}
            </div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">耗时</div>
            <div class="detail-value">{{ formatDuration(run.durationMs) }}</div>
          </v-col>
          <v-col cols="12" md="6">
            <div class="detail-label">退出码</div>
            <div class="detail-value mono">{{ run.exitCode ?? '—' }}</div>
          </v-col>
        </v-row>

        <div class="detail-label mb-2">输出</div>
        <pre class="code-block">{{ run.output || '（无输出）' }}</pre>
      </v-card-text>

      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" @click="open = false">关闭</v-btn>
      </v-card-actions>
    </v-card>

    <v-snackbar v-model="copied" timeout="1500" color="success" location="bottom">
      已复制输出
    </v-snackbar>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'

import type { JobRun } from '@/types'
import { formatDateTime, formatDuration, triggerLabel } from '@/utils/format'

import StatusChip from './StatusChip.vue'

const props = defineProps<{
  modelValue: boolean
  run: JobRun | null
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
}>()

const copied = ref(false)

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

async function copyOutput() {
  if (!props.run?.output) return
  try {
    await navigator.clipboard.writeText(props.run.output)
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
</style>
