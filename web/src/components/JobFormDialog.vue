<template>
  <v-dialog v-model="open" max-width="760" :persistent="saving">
    <v-card>
      <v-card-title class="d-flex align-center ga-3 pt-5 px-6">
        <v-icon
          :icon="isEditing ? 'mdi-pencil-outline' : 'mdi-plus-circle-outline'"
          color="primary"
        />
        <span>{{ isEditing ? '编辑任务' : '新建任务' }}</span>
      </v-card-title>

      <v-card-text class="px-6">
        <v-alert
          v-if="error"
          type="error"
          variant="tonal"
          density="compact"
          class="mb-4"
        >
          {{ error }}
        </v-alert>

        <v-row dense>
          <v-col cols="12" md="6">
            <v-text-field
              v-model="form.name"
              label="任务名称"
              placeholder="例如 nightly-report"
              hide-details="auto"
            />
          </v-col>
          <v-col cols="12" md="6">
            <v-text-field
              v-model="form.labelsText"
              label="节点标签要求（可选）"
              placeholder="env=prod, zone=a"
              hint="key=value，逗号分隔；需要节点具备全部标签才会分派"
              persistent-hint
            />
          </v-col>

          <v-col cols="12">
            <v-text-field v-model="form.description" label="描述（可选）" hide-details="auto" />
          </v-col>

          <v-col cols="12">
            <v-textarea
              v-model="form.command"
              label="执行命令"
              rows="3"
              placeholder="echo hello from crabscheduler"
              hint="Agent 上通过 sh -c 执行（Windows 为 cmd /C）"
              persistent-hint
              class="mono-field"
            />
          </v-col>

          <v-col cols="12" md="6">
            <v-text-field
              v-model="form.workingDir"
              label="工作目录（可选）"
              placeholder="/srv/app"
              hide-details="auto"
            />
          </v-col>

          <v-col cols="12" md="6">
            <v-select
              v-model="form.scheduleKind"
              :items="scheduleOptions"
              item-title="title"
              item-value="value"
              label="调度方式"
              hide-details="auto"
            />
          </v-col>

          <v-col v-if="form.scheduleKind !== 'manual'" cols="12">
            <v-text-field
              v-model="form.scheduleExpr"
              :label="form.scheduleKind === 'cron' ? 'Cron 表达式' : '间隔'"
              :hint="scheduleHint"
              :placeholder="schedulePlaceholder"
              persistent-hint
            />
          </v-col>

          <v-col cols="6" md="3">
            <v-text-field
              v-model="form.maxConcurrency"
              type="number"
              min="1"
              label="最大并发"
              hide-details="auto"
            />
          </v-col>
          <v-col cols="6" md="3">
            <v-text-field
              v-model="form.timeoutSecs"
              type="number"
              min="1"
              label="超时（秒）"
              hide-details="auto"
            />
          </v-col>

          <v-col cols="12">
            <v-switch
              v-model="form.enabled"
              color="primary"
              label="启用任务"
              density="compact"
              hide-details
            />
          </v-col>
        </v-row>
      </v-card-text>

      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="saving" @click="close">取消</v-btn>
        <v-btn color="primary" :loading="saving" @click="submit">
          {{ isEditing ? '保存修改' : '创建任务' }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'

import { jobsApi } from '@/api'
import type { JobView, ScheduleKind } from '@/types'
import { formatLabels, parseLabels } from '@/utils/format'

const props = defineProps<{
  modelValue: boolean
  job: JobView | null
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
  (event: 'saved'): void
}>()

interface JobFormState {
  name: string
  description: string
  command: string
  workingDir: string
  scheduleKind: ScheduleKind
  scheduleExpr: string
  maxConcurrency: string
  timeoutSecs: string
  labelsText: string
  enabled: boolean
}

function emptyForm(): JobFormState {
  return {
    name: '',
    description: '',
    command: '',
    workingDir: '',
    scheduleKind: 'interval',
    scheduleExpr: '5m',
    maxConcurrency: '1',
    timeoutSecs: '300',
    labelsText: '',
    enabled: true,
  }
}

const form = reactive<JobFormState>(emptyForm())
const saving = ref(false)
const error = ref<string | null>(null)

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

const isEditing = computed(() => props.job !== null)

const scheduleOptions: Array<{ title: string; value: ScheduleKind }> = [
  { title: '固定间隔', value: 'interval' },
  { title: 'Cron 表达式', value: 'cron' },
  { title: '仅手动触发', value: 'manual' },
]

const scheduleHint = computed(() =>
  form.scheduleKind === 'cron'
    ? '分 时 日 月 周，例如 */5 * * * *；也支持带秒的 6 段表达式'
    : '例如 30s、5m、2h、1d',
)

const schedulePlaceholder = computed(() =>
  form.scheduleKind === 'cron' ? '*/5 * * * *' : '5m',
)

watch(
  () => props.modelValue,
  (visible) => {
    if (!visible) return
    error.value = null
    const job = props.job
    Object.assign(
      form,
      job
        ? {
            name: job.name,
            description: job.description,
            command: job.command,
            workingDir: job.workingDir ?? '',
            scheduleKind: job.scheduleKind,
            scheduleExpr: job.scheduleExpr,
            maxConcurrency: String(job.maxConcurrency),
            timeoutSecs: String(job.timeoutSecs),
            labelsText: formatLabels(job.labels),
            enabled: job.enabled,
          }
        : emptyForm(),
    )
  },
  { immediate: true },
)

watch(
  () => form.scheduleKind,
  (kind) => {
    if (kind === 'manual') {
      form.scheduleExpr = ''
    } else if (!form.scheduleExpr.trim()) {
      form.scheduleExpr = kind === 'cron' ? '*/5 * * * *' : '5m'
    }
  },
)

function close() {
  if (saving.value) return
  open.value = false
}

async function submit() {
  error.value = null

  const name = form.name.trim()
  const command = form.command.trim()
  if (!name) {
    error.value = '请填写任务名称'
    return
  }
  if (!command) {
    error.value = '请填写执行命令'
    return
  }

  const maxConcurrency = Number(form.maxConcurrency)
  if (!Number.isInteger(maxConcurrency) || maxConcurrency < 1) {
    error.value = '最大并发必须是正整数'
    return
  }

  const timeoutSecs = Number(form.timeoutSecs)
  if (!Number.isInteger(timeoutSecs) || timeoutSecs < 1) {
    error.value = '超时时间必须是正整数'
    return
  }

  let labels: Record<string, string>
  try {
    labels = parseLabels(form.labelsText)
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
    return
  }

  const scheduleExpr = form.scheduleKind === 'manual' ? '' : form.scheduleExpr.trim()
  if (form.scheduleKind !== 'manual' && !scheduleExpr) {
    error.value = '请填写调度表达式'
    return
  }

  const payload = {
    name,
    description: form.description.trim(),
    command,
    workingDir: form.workingDir.trim(),
    scheduleKind: form.scheduleKind,
    scheduleExpr,
    enabled: form.enabled,
    maxConcurrency,
    timeoutSecs,
    labels,
  }

  saving.value = true
  try {
    if (props.job) {
      await jobsApi.update(props.job.id, payload)
    } else {
      await jobsApi.create(payload)
    }
    emit('saved')
    open.value = false
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}
</script>

<style scoped>
.mono-field :deep(textarea) {
  font-family: 'JetBrains Mono', 'SFMono-Regular', ui-monospace, Menlo, monospace;
  font-size: 0.85rem;
}
</style>