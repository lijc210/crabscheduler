<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">{{ $t('工作流任务记录') }}</h1>
      <div class="page-subtitle">{{ $t('每条记录代表一次完整工作流运行；打开记录查看每个步骤的状态和执行日志') }}</div>
    </div>
    <div class="d-flex align-center flex-wrap ga-2">
      <RefreshIntervalSelect v-model="refreshSecs" />
      <v-btn variant="outlined" prepend-icon="mdi-refresh" :loading="loading" @click="load">{{ $t('刷新') }}</v-btn>
    </div>
  </div>

  <RunNavTabs />

  <v-alert v-if="error" type="error" variant="tonal" class="mb-5" closable @click:close="error = ''">
    {{ error }}
  </v-alert>

  <v-card class="surface-card mb-5">
    <v-card-text class="d-flex flex-wrap ga-3 align-center">
      <v-autocomplete
        v-model="filterWorkflow"
        :items="workflowOptions"
        item-title="title"
        item-value="value"
        :label="$t('工作流')"
        :placeholder="$t('输入工作流名称搜索')"
        :no-data-text="$t('没有匹配的工作流')"
        density="compact"
        variant="outlined"
        hide-details
        class="run-filter run-filter-wide"
      />
      <v-select
        v-model="filterStatus"
        :items="statusOptions"
        item-title="title"
        item-value="value"
        :label="$t('状态')"
        density="compact"
        variant="outlined"
        hide-details
        class="run-filter"
      />
    </v-card-text>
  </v-card>

  <v-card class="surface-card">
    <ResponsiveTable :label="$t('工作流执行记录列表')">
      <thead>
        <tr>
          <th class="text-left">{{ $t('工作流') }}</th>
          <th class="text-left">{{ $t('状态') }}</th>
          <th class="text-left">{{ $t('触发') }}</th>
          <th class="text-left">{{ $t('步骤进度') }}</th>
          <th class="text-left">{{ $t('开始时间') }}</th>
          <th class="text-left">{{ $t('耗时') }}</th>
          <th v-if="canWriteWorkspace" class="text-left">{{ $t('操作') }}</th>
        </tr>
      </thead>
      <tbody role="rowgroup">
        <tr v-for="run in runs" :key="run.id" role="row" tabindex="0" class="hover-row"
          @click="openRun(run)" @keydown.enter.self="openRun(run)">
          <td role="cell" :data-label="$t('工作流')">
            <div class="font-weight-medium">{{ run.workflowName ?? run.workflowId }}</div>
            <div class="text-caption text-medium-emphasis mono">{{ run.id.slice(0, 8) }}</div>
          </td>
          <td role="cell" :data-label="$t('状态')">
            <v-chip :color="workflowStatus(run.status).color" size="small" variant="tonal">
              {{ workflowStatus(run.status).label }}
            </v-chip>
          </td>
          <td role="cell" :data-label="$t('触发')" class="text-medium-emphasis">{{ triggerLabel(run.trigger) }}</td>
          <td role="cell" :data-label="$t('步骤进度')" class="text-medium-emphasis">{{ progressLabel(run) }}</td>
          <td role="cell" :data-label="$t('开始时间')" class="text-medium-emphasis">{{ formatDateTime(run.startedAt ?? run.queuedAt) }}</td>
          <td role="cell" :data-label="$t('耗时')" class="text-medium-emphasis">{{ workflowDuration(run) }}</td>
          <td v-if="canWriteWorkspace" role="cell" :data-label="$t('操作')">
            <v-btn icon="mdi-delete-outline" variant="text" size="small" color="error"
              :disabled="run.status === 'queued' || run.status === 'running'"
              :aria-label="$t('删除工作流执行记录') + ' ' + run.id"
              :title="run.status === 'queued' || run.status === 'running'
                ? $t('请等待执行结束后再删除')
                : $t('删除这条工作流记录及其步骤执行记录')"
              @click.stop="openDelete(run)" />
          </td>
        </tr>
        <tr v-if="!loading && runs.length === 0" role="row">
          <td :colspan="canWriteWorkspace ? 7 : 6" role="cell"><div class="empty-hint">{{ $t('没有符合筛选条件的工作流执行记录。') }}</div></td>
        </tr>
      </tbody>
    </ResponsiveTable>
    <v-card-actions class="px-5 pb-4">
      <span class="text-caption text-medium-emphasis">{{ $t('第') }} {{ page }} / {{ pages }} {{ $t('页') }} · {{ $t('共') }} {{ total }} {{ $t('条') }}</span>
      <v-spacer />
      <v-btn icon="mdi-chevron-left" :aria-label="$t('上一页')" variant="text" size="small"
        :disabled="offset === 0" @click="goPage(-1)" />
      <v-btn icon="mdi-chevron-right" :aria-label="$t('下一页')" variant="text" size="small"
        :disabled="offset + limit >= total" @click="goPage(1)" />
    </v-card-actions>
    <v-card-text v-if="loading" class="text-center text-medium-emphasis">{{ $t('正在加载执行记录…') }}</v-card-text>
  </v-card>

  <v-dialog v-model="detailOpen" max-width="900" :fullscreen="xs" scrollable aria-labelledby="workflow-run-title">
    <v-card v-if="detail">
      <v-card-title id="workflow-run-title" class="d-flex align-center ga-3 pt-5 px-6">
        <span class="text-truncate">{{ detail.workflowName ?? $t('工作流') }} · {{ $t('执行详情') }}</span>
        <v-chip :color="workflowStatus(detail.status).color" size="small" variant="tonal">
          {{ workflowStatus(detail.status).label }}
        </v-chip>
        <v-spacer />
        <v-btn icon="mdi-close" variant="text" size="small" :aria-label="$t('关闭详情')" @click="detailOpen = false" />
      </v-card-title>
      <v-card-text class="px-4 px-sm-6">
        <v-row dense class="mb-4">
          <v-col cols="12" sm="6"><div class="detail-label">{{ $t('工作流执行 ID') }}</div><div class="detail-value mono">{{ detail.id }}</div></v-col>
          <v-col cols="12" sm="6"><div class="detail-label">{{ $t('触发方式') }}</div><div class="detail-value">{{ triggerLabel(detail.trigger) }}</div></v-col>
          <v-col cols="12" sm="6"><div class="detail-label">{{ $t('开始时间') }}</div><div class="detail-value">{{ formatDateTime(detail.startedAt ?? detail.queuedAt) }}</div></v-col>
          <v-col cols="12" sm="6"><div class="detail-label">{{ $t('结束时间') }}</div><div class="detail-value">{{ formatDateTime(detail.finishedAt) }}</div></v-col>
        </v-row>
        <v-alert v-if="detailError" type="error" variant="tonal" class="mb-4">{{ detailError }}</v-alert>
        <v-list lines="two" class="border rounded">
          <v-list-item v-for="(step, index) in detail.steps" :key="`${step.jobId}-${step.position}`">
            <template #prepend>
              <v-avatar :color="stepStatus(step.status).color" size="32" variant="tonal">{{ index + 1 }}</v-avatar>
            </template>
            <v-list-item-title>{{ step.jobName }}</v-list-item-title>
            <v-list-item-subtitle>
              {{ stepStatus(step.status).label }}
              <span v-if="dependencyText(step)"> · 前置：{{ dependencyText(step) }}</span>
              <span v-if="step.jobRun"> · {{ formatDateTime(step.jobRun.startedAt ?? step.jobRun.queuedAt) }} · {{ formatDuration(step.jobRun.durationMs) }}</span>
            </v-list-item-subtitle>
            <template #append>
              <v-btn v-if="step.jobRun" icon="mdi-text-box-outline" size="small" variant="text"
                :aria-label="`查看 ${step.jobName} 执行输出`" :title="$t('查看执行输出')" @click="openStepRun(step.jobRun)" />
            </template>
          </v-list-item>
          <v-list-item v-if="!detail.steps.length" :title="$t('没有步骤信息')" />
        </v-list>
      </v-card-text>
      <v-card-actions class="px-6 pb-5"><v-spacer /><v-btn variant="text" @click="detailOpen = false">{{ $t('关闭') }}</v-btn></v-card-actions>
    </v-card>
    <v-card v-else-if="detailLoading"><v-card-text class="pa-8"><v-progress-linear indeterminate color="primary" /></v-card-text></v-card>
    <v-card v-else-if="detailError"><v-card-text class="pa-6"><v-alert type="error" variant="tonal">{{ detailError }}</v-alert></v-card-text></v-card>
  </v-dialog>
  <v-dialog v-model="deleteOpen" max-width="460" :persistent="deleting">
    <v-card class="surface-card">
      <v-card-title class="px-5 pt-5">{{ $t('删除工作流执行记录？') }}</v-card-title>
      <v-card-text class="px-5 text-medium-emphasis">
        <p class="text-body-2 mb-2">
          工作流「{{ runToDelete?.workflowName ?? runToDelete?.workflowId }}」· {{ runToDelete?.id.slice(0, 8) }}
        </p>
        <p class="text-body-2">{{ $t('删除后该记录、各步骤的执行记录及输出日志将永久消失，无法恢复。') }}</p>
      </v-card-text>
      <v-card-actions class="px-5 pb-4">
        <v-spacer />
        <v-btn variant="text" :disabled="deleting" @click="deleteOpen = false">{{ $t('取消') }}</v-btn>
        <v-btn color="error" variant="tonal" :loading="deleting" @click="confirmDelete">{{ $t('删除') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-snackbar v-model="snackbar.open" :color="snackbar.color" timeout="3000" location="bottom right">
    {{ snackbar.message }}
  </v-snackbar>

  <RunDetailDialog v-model="runDialogOpen" :run="selectedRun" />
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { useDisplay } from 'vuetify'

import { workflowsApi } from '@/api'
import { canWriteWorkspace } from '@/api/auth'
import RefreshIntervalSelect from '@/components/RefreshIntervalSelect.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import RunDetailDialog from '@/components/RunDetailDialog.vue'
import RunNavTabs from '@/components/RunNavTabs.vue'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import type { JobRun, WorkflowRun, WorkflowRunStatus, WorkflowRunStep, WorkflowView } from '@/types'
import { formatDateTime, formatDuration, triggerLabel } from '@/utils/format'
import { dependencyLabels } from '@/utils/workflowGraph'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const { xs } = useDisplay()
const runs = ref<WorkflowRun[]>([])
const total = ref(0)
const loading = ref(false)
const error = ref('')
const limit = 25
const offset = ref(0)
const page = computed(() => Math.floor(offset.value / limit) + 1)
const pages = computed(() => Math.max(1, Math.ceil(total.value / limit)))
const refreshSecs = useAutoRefresh('workflow-runs', load, () => !loading.value)

const filterWorkflow = ref('')
const filterStatus = ref<WorkflowRunStatus | ''>('')
const workflows = ref<WorkflowView[]>([])

const statusOptions = computed(() => [
  { title: t('全部状态'), value: '' },
  { title: t('排队中'), value: 'queued' },
  { title: t('运行中'), value: 'running' },
  { title: t('成功'), value: 'succeeded' },
  { title: t('失败'), value: 'failed' },
  { title: t('已取消'), value: 'canceled' },
])

const workflowOptions = computed(() => [
  { title: t('全部工作流'), value: '' },
  ...workflows.value.map((workflow) => ({ title: workflow.name, value: workflow.id })),
])
const detail = ref<WorkflowRun | null>(null)
const detailOpen = ref(false)
const detailLoading = ref(false)
const detailError = ref('')
const selectedRun = ref<JobRun | null>(null)
const runDialogOpen = ref(false)

const runToDelete = ref<WorkflowRun | null>(null)
const deleteOpen = ref(false)
const deleting = ref(false)
const snackbar = reactive({ open: false, message: '', color: 'success' as 'success' | 'error' })

function notify(message: string, color: 'success' | 'error' = 'success') {
  snackbar.message = message
  snackbar.color = color
  snackbar.open = true
}

function workflowStatus(status: WorkflowRunStatus) {
  switch (status) {
    case 'queued': return { label: t('排队中'), color: 'secondary' }
    case 'running': return { label: t('运行中'), color: 'info' }
    case 'succeeded': return { label: t('成功'), color: 'success' }
    case 'failed': return { label: t('失败'), color: 'error' }
    case 'canceled': return { label: t('已取消'), color: 'grey' }
  }
}

function stepStatus(status: string) {
  switch (status) {
    case 'queued': return { label: t('排队中'), color: 'secondary' }
    case 'running': return { label: t('运行中'), color: 'info' }
    case 'succeeded': return { label: t('成功'), color: 'success' }
    case 'failed': return { label: t('失败'), color: 'error' }
    case 'skipped': return { label: t('已跳过'), color: 'grey' }
    default: return { label: t('等待中'), color: 'grey' }
  }
}

/** Names of the steps this one waits for, resolved inside the same run. */
function dependencyText(step: WorkflowRunStep) {
  return dependencyLabels(step, detail.value?.steps ?? [], (candidate) => candidate.jobName).join('、')
}

function progressLabel(run: WorkflowRun) {
  const { succeeded = 0, totalSteps = 0 } = run.steps.reduce((counts, step) => {
    counts.totalSteps++
    if (step.status === 'succeeded') counts.succeeded++
    return counts
  }, { succeeded: 0, totalSteps: 0 })
  return `${succeeded}/${totalSteps} 步完成`
}

function workflowDuration(run: WorkflowRun) {
  if (!run.startedAt) return '—'
  const end = run.finishedAt ? new Date(run.finishedAt).getTime() : Date.now()
  return formatDuration(Math.max(0, end - new Date(run.startedAt).getTime()))
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    const result = await workflowsApi.runs({
      workflowId: filterWorkflow.value || undefined,
      status: filterStatus.value || undefined,
      limit,
      offset: offset.value,
    })
    runs.value = result.items
    total.value = result.total
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

watch([filterWorkflow, filterStatus], () => {
  offset.value = 0
  void load()
})

onMounted(async () => {
  try {
    workflows.value = await workflowsApi.list()
  } catch {
    // 工作流筛选是辅助功能，加载失败时保持「全部工作流」即可。
  }
})

function goPage(direction: number) {
  offset.value = Math.max(0, offset.value + direction * limit)
  void load()
}

function openDelete(run: WorkflowRun) {
  if (!canWriteWorkspace.value) return
  runToDelete.value = run
  deleteOpen.value = true
}

async function confirmDelete() {
  const run = runToDelete.value
  if (!run || deleting.value) return
  deleting.value = true
  try {
    await workflowsApi.removeRun(run.id)
    deleteOpen.value = false
    notify(t('工作流执行记录已删除'))
    if (detailOpen.value && detail.value?.id === run.id) detailOpen.value = false
    await load()
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    deleting.value = false
  }
}

async function openRun(run: WorkflowRun) {
  detailOpen.value = true
  detail.value = null
  detailError.value = ''
  detailLoading.value = true
  try {
    detail.value = await workflowsApi.getRun(run.id)
  } catch (err) {
    detailError.value = err instanceof Error ? err.message : String(err)
  } finally {
    detailLoading.value = false
  }
}

function openStepRun(run: JobRun) {
  selectedRun.value = run
  runDialogOpen.value = true
}

</script>

<style scoped>
.run-filter {
  flex: 1 1 160px;
  max-width: 200px;
  min-width: 0;
}

.run-filter-wide {
  flex-basis: 200px;
  max-width: 280px;
}

@media (max-width: 599.98px) {
  .run-filter {
    flex-basis: 100%;
    max-width: none;
  }
}
</style>
