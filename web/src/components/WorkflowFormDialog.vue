<template>
  <v-dialog v-model="open" max-width="720" :fullscreen="xs" :persistent="saving" scrollable>
    <v-card>
      <v-card-title class="pt-5 px-6">{{ workflow ? '编辑工作流' : '新建工作流' }}</v-card-title>
      <v-card-text class="px-4 px-sm-6">
        <v-alert v-if="error" type="error" variant="tonal" density="compact" class="mb-4">{{ error }}</v-alert>
        <v-row dense>
          <v-col cols="12">
            <v-text-field v-model="name" label="工作流名称" maxlength="120" autofocus />
          </v-col>
          <v-col cols="12">
            <v-text-field v-model="description" label="描述（可选）" />
          </v-col>
          <v-col cols="12" sm="6">
            <v-select v-model="scheduleKind" :items="scheduleOptions" label="启动方式" />
          </v-col>
          <v-col v-if="scheduleKind !== 'manual'" cols="12" sm="6">
            <v-text-field v-model="scheduleExpr" :label="scheduleKind === 'cron' ? 'Cron 表达式（UTC）' : '执行间隔'"
              :placeholder="scheduleKind === 'cron' ? '0 0 2 * * *' : '5m'"
              :hint="scheduleKind === 'cron' ? '支持 5 或 6 段 Cron' : '例如 30s、5m、2h、1d'" persistent-hint />
          </v-col>
          <v-col cols="12">
            <v-autocomplete v-model="stepJobIds" :items="jobOptions" item-title="title" item-value="value"
              label="工作流步骤" multiple chips closable-chips :loading="loadingJobs"
              hint="按选择顺序执行；每一步成功后才会启动下一步。任务加入工作流后不会再单独调度。"
              persistent-hint no-data-text="请先在任务管理中创建普通任务" />
          </v-col>
          <v-col cols="12">
            <v-list v-if="stepJobIds.length" density="compact" class="border rounded">
              <v-list-item v-for="(jobId, index) in stepJobIds" :key="jobId"
                :title="`${index + 1}. ${jobTitle(jobId)}`" :subtitle="jobId.slice(0, 8)">
                <template #append>
                  <v-btn icon="mdi-chevron-up" size="small" variant="text" :disabled="index === 0"
                    :aria-label="`上移步骤 ${index + 1}`" @click="moveStep(index, -1)" />
                  <v-btn icon="mdi-chevron-down" size="small" variant="text" :disabled="index === stepJobIds.length - 1"
                    :aria-label="`下移步骤 ${index + 1}`" @click="moveStep(index, 1)" />
                </template>
              </v-list-item>
            </v-list>
          </v-col>
          <v-col cols="12">
            <v-switch v-model="enabled" color="primary" label="启用工作流" density="compact" hide-details />
          </v-col>
        </v-row>
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="saving" @click="open = false">取消</v-btn>
        <v-btn color="primary" :loading="saving" @click="submit">保存</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useDisplay } from 'vuetify'

import { jobsApi, workflowsApi } from '@/api'
import type { JobView, SaveWorkflowInput, ScheduleKind, WorkflowView } from '@/types'

const props = defineProps<{ modelValue: boolean; workflow: WorkflowView | null }>()
const emit = defineEmits<{ (event: 'update:modelValue', value: boolean): void; (event: 'saved'): void }>()
const { xs } = useDisplay()

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})
const name = ref('')
const description = ref('')
const scheduleKind = ref<ScheduleKind>('interval')
const scheduleExpr = ref('5m')
const enabled = ref(true)
const stepJobIds = ref<string[]>([])
const jobs = ref<JobView[]>([])
const loadingJobs = ref(false)
const saving = ref(false)
const error = ref('')

const scheduleOptions = [
  { title: '固定间隔', value: 'interval' },
  { title: 'Cron 表达式', value: 'cron' },
  { title: '仅手动触发', value: 'manual' },
]
const jobOptions = computed(() => {
  const names = new Map(jobs.value.map((job) => [job.id, job.name]))
  props.workflow?.stepJobIds.forEach((id, index) => {
    if (!names.has(id)) names.set(id, props.workflow?.stepJobNames[index] ?? `任务 ${id.slice(0, 8)}`)
  })
  return [...names].map(([value, title]) => ({ value, title }))
})

function jobTitle(id: string) {
  return jobOptions.value.find((option) => option.value === id)?.title ?? id
}

function moveStep(index: number, direction: -1 | 1) {
  const next = index + direction
  if (next < 0 || next >= stepJobIds.value.length) return
  const ids = [...stepJobIds.value]
  ;[ids[index], ids[next]] = [ids[next], ids[index]]
  stepJobIds.value = ids
}

watch(() => props.modelValue, async (visible) => {
  if (!visible) return
  error.value = ''
  const workflow = props.workflow
  name.value = workflow?.name ?? ''
  description.value = workflow?.description ?? ''
  scheduleKind.value = workflow?.scheduleKind ?? 'interval'
  scheduleExpr.value = workflow?.scheduleExpr ?? '5m'
  enabled.value = workflow?.enabled ?? true
  stepJobIds.value = [...(workflow?.stepJobIds ?? [])]
  loadingJobs.value = true
  try {
    jobs.value = await jobsApi.list()
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loadingJobs.value = false
  }
}, { immediate: true })

async function submit() {
  error.value = ''
  if (!name.value.trim()) {
    error.value = '请填写工作流名称'
    return
  }
  if (!stepJobIds.value.length) {
    error.value = '至少选择一个任务步骤'
    return
  }
  const payload: SaveWorkflowInput = {
    name: name.value.trim(),
    description: description.value.trim(),
    scheduleKind: scheduleKind.value,
    scheduleExpr: scheduleKind.value === 'manual' ? '' : scheduleExpr.value.trim(),
    enabled: enabled.value,
    stepJobIds: stepJobIds.value,
  }
  saving.value = true
  try {
    if (props.workflow) await workflowsApi.update(props.workflow.id, payload)
    else await workflowsApi.create(payload)
    emit('saved')
    open.value = false
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}
</script>
