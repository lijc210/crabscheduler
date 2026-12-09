<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">{{ $t('工作流任务') }}</h1>
      <div class="page-subtitle">{{ $t('步骤按依赖编排，前置步骤全部成功后自动接续；执行节点和回调统一配置') }}</div>
    </div>
    <v-btn v-if="canWriteWorkspace" color="primary" prepend-icon="mdi-plus" @click="openCreate">{{ $t('新建工作流') }}</v-btn>
  </div>

  <JobNavTabs />

  <v-alert v-if="error" type="error" variant="tonal" class="mb-5" closable @click:close="error = ''">
    {{ error }}
  </v-alert>

  <v-card class="surface-card">
    <v-card-text class="d-flex flex-wrap align-center ga-3">
      <v-text-field v-model="search" :label="$t('搜索工作流')" :placeholder="$t('名称、描述或步骤名称')"
        prepend-inner-icon="mdi-magnify" clearable density="compact" variant="outlined" hide-details
        class="workflow-search-filter" />
      <v-autocomplete v-model="filterAgent" :items="agentOptions" :label="$t('节点工作流')"
        :placeholder="$t('输入名称或主机名搜索')" :no-data-text="$t('没有匹配的节点')" clearable
        density="compact" variant="outlined" hide-details class="workflow-list-filter" />
      <v-select v-model="filterLabel" :items="labelOptions" :label="$t('标签工作流')" :placeholder="$t('全部标签')" clearable
        density="compact" variant="outlined" hide-details class="workflow-list-filter" />
      <span v-if="!loading && !error" class="text-caption text-medium-emphasis">{{ $t('显示') }} {{ filteredWorkflows.length }} / {{ workflows.length }} 个工作流</span>
      <v-btn v-if="filtersActive" variant="text" size="small" @click="resetFilters">{{ $t('清除筛选') }}</v-btn>
    </v-card-text>
    <ResponsiveTable :label="$t('工作流列表')">
      <thead>
        <tr>
          <th class="text-left">{{ $t('工作流') }}</th>
          <th class="text-left">{{ $t('调度') }}</th>
          <th class="text-left">{{ $t('启用') }}</th>
          <th class="text-left">{{ $t('下次运行') }}</th>
          <th class="text-left">{{ $t('执行步骤') }}</th>
          <th class="text-right">{{ $t('操作') }}</th>
        </tr>
      </thead>
      <tbody role="rowgroup">
        <tr v-for="workflow in filteredWorkflows" :key="workflow.id" role="row">
          <td role="cell" :data-label="$t('工作流')">
            <div class="font-weight-medium">{{ workflow.name }}</div>
            <div class="text-caption text-medium-emphasis">{{ workflow.description || workflow.id.slice(0, 8) }}</div>
            <v-tooltip v-if="workflow.disableReason === 'consecutive_failures'" location="top" max-width="280"
              :text="$t('连续失败达到上限后由系统自动停用，避免空转；排查原因后重新启用即可恢复调度')">
              <template #activator="{ props: tipProps }">
                <v-chip v-bind="tipProps" size="x-small" color="warning" variant="tonal" label class="mt-1"
                  prepend-icon="mdi-shield-alert-outline">{{ $t('连续失败停用') }}</v-chip>
              </template>
            </v-tooltip>
          </td>
          <td role="cell" :data-label="$t('调度')" class="text-medium-emphasis">
            {{ scheduleText(workflow) }}
          </td>
          <td role="cell" :data-label="$t('启用')">
            <v-switch
              :model-value="workflow.enabled"
              color="primary"
              density="compact"
              hide-details
              :aria-label="`启用工作流 ${workflow.name}`"
              :disabled="!canWriteWorkspace || pendingId === workflow.id"
              @update:model-value="(value) => setEnabled(workflow, value === true)"
            />
          </td>
          <td role="cell" :data-label="$t('下次运行')" class="text-medium-emphasis">
            {{ workflow.enabled ? formatDateTime(workflow.nextRunAt) : '—' }}
          </td>
          <td role="cell" :data-label="$t('执行步骤')">
            <div class="d-flex flex-wrap align-center ga-1">
              <template v-for="(layer, layerIndex) in stepLayers(workflow.steps)" :key="layerIndex">
                <v-icon v-if="layerIndex > 0" icon="mdi-arrow-right" size="14" />
                <template v-for="(step, stepIndex) in layer" :key="step.id">
                  <span v-if="stepIndex > 0" class="text-caption text-medium-emphasis">∥</span>
                  <v-chip size="small" variant="tonal">{{ step.name }}</v-chip>
                </template>
              </template>
              <span v-if="!workflow.steps.length" class="text-medium-emphasis">{{ $t('无步骤') }}</span>
            </div>
          </td>
          <td role="cell" :data-label="$t('操作')" class="text-right">
            <div class="d-flex justify-end ga-1">
              <v-tooltip :text="$t('查看工作流计划')" location="top">
                <template #activator="{ props: tooltipProps }">
                  <v-btn v-bind="tooltipProps" icon="mdi-calendar-clock-outline" size="small" variant="text"
                    :aria-label="`查看工作流计划 ${workflow.name}`" @click="previewTarget = workflow" />
                </template>
              </v-tooltip>
              <v-tooltip v-if="canWriteWorkspace" :text="$t('立即运行')" location="top">
                <template #activator="{ props: tooltipProps }">
                  <v-btn v-bind="tooltipProps" icon="mdi-play-circle-outline" size="small" variant="text"
                    color="primary" :loading="pendingId === workflow.id"
                    :aria-label="`立即运行 ${workflow.name}`" @click="trigger(workflow)" />
                </template>
              </v-tooltip>
              <v-tooltip v-if="canWriteWorkspace" :text="$t('编辑')" location="top">
                <template #activator="{ props: tooltipProps }">
                  <v-btn v-bind="tooltipProps" icon="mdi-pencil-outline" size="small" variant="text"
                    :aria-label="`编辑 ${workflow.name}`" @click="openEdit(workflow)" />
                </template>
              </v-tooltip>
              <v-tooltip v-if="canWriteWorkspace" :text="$t('删除')" location="top">
                <template #activator="{ props: tooltipProps }">
                  <v-btn v-bind="tooltipProps" icon="mdi-delete-outline" size="small" variant="text"
                    color="error" :aria-label="`删除 ${workflow.name}`" @click="deleteTarget = workflow" />
                </template>
              </v-tooltip>
            </div>
          </td>
        </tr>
        <tr v-if="!loading && filteredWorkflows.length === 0" role="row">
          <td colspan="6" role="cell">
            <div class="empty-hint">
              {{ filtersActive ? '没有匹配当前筛选的工作流。' : '还没有工作流。创建工作流后，统一选择执行节点和回调，再添加脚本步骤。' }}
            </div>
          </td>
        </tr>
      </tbody>
    </ResponsiveTable>
    <v-card-text v-if="loading" class="text-center text-medium-emphasis">{{ $t('正在加载工作流…') }}</v-card-text>
  </v-card>

  <WorkflowFormDialog v-model="formOpen" :workflow="editingWorkflow" @saved="load" />

  <v-dialog v-model="previewOpen" max-width="520" aria-labelledby="workflow-schedule-preview-title">
    <v-card>
      <v-card-title id="workflow-schedule-preview-title" class="pt-5 px-6">{{ $t('执行时间预览') }}</v-card-title>
      <v-card-text class="px-6">
        <div class="font-weight-medium">{{ previewTarget?.name }}</div>
        <div v-if="previewTarget" class="text-caption text-medium-emphasis mb-4">
          {{ scheduleText(previewTarget) }}
        </div>
        <v-progress-linear v-if="previewLoading" indeterminate :aria-label="$t('正在加载执行时间')" />
        <v-alert v-else-if="previewError" variant="tonal" type="error" density="compact">
          {{ previewError }}
        </v-alert>
        <template v-else-if="preview">
          <p v-if="!preview.enabled">{{ $t('工作流已停用，不会自动触发。') }}</p>
          <p v-else-if="previewTarget?.scheduleKind === 'manual'">{{ $t('此工作流仅手动触发，没有计划时间。') }}</p>
          <p v-else-if="!preview.runTimes.length">{{ $t('没有未来的计划触发时间。') }}</p>
          <template v-else>
            <p class="text-caption text-medium-emphasis mb-2">{{ $t('以下为预计触发时间（浏览器本地时间），实际执行受节点与并发限制影响。') }}</p>
            <ol class="pl-6">
              <li v-for="time in preview.runTimes" :key="time" class="py-1">
                <time :datetime="time" class="mono">{{ formatDateTime(time) }}</time>
              </li>
            </ol>
          </template>
        </template>
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" @click="previewOpen = false">{{ $t('关闭') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="deleteOpen" max-width="440">
    <v-card>
      <v-card-title class="pt-5 px-6">{{ $t('删除工作流') }}</v-card-title>
      <v-card-text>确认删除「{{ deleteTarget?.name }}」？工作流及其定义会删除，历史运行记录会保留；独立任务不受影响。</v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="deleting" @click="deleteTarget = null">{{ $t('取消') }}</v-btn>
        <v-btn color="error" :loading="deleting" @click="removeWorkflow">{{ $t('删除') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-snackbar v-model="notice.open" :color="notice.color" timeout="3000" location="bottom right">
    {{ notice.message }}
  </v-snackbar>
</template>

<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'

import { canWriteWorkspace } from '@/api/auth'
import { agentsApi, workflowsApi } from '@/api'
import JobNavTabs from '@/components/JobNavTabs.vue'
import WorkflowFormDialog from '@/components/WorkflowFormDialog.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import type { AgentOverview, JobSchedulePreview, WorkflowView } from '@/types'
import { formatDateTime, scheduleText } from '@/utils/format'
import { stepLayers } from '@/utils/workflowGraph'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const workflows = ref<WorkflowView[]>([])
const search = ref('')
const filterAgent = ref<string | null>(null)
const filterLabel = ref<string | null>(null)
const agents = ref<AgentOverview[]>([])
const agentOptions = computed(() => [
  { title: t('全部节点'), value: '' },
  ...agents.value.map(agent => ({ title: `${agent.name} · ${agent.hostname}`, value: agent.id })),
])
const labelOptions = computed(() => {
  const labels = new Map<string, { title: string; value: string }>()
  for (const workflow of workflows.value) {
    for (const step of workflow.steps) {
      for (const [key, value] of Object.entries(step.labels)) {
        const encoded = JSON.stringify([key, value])
        labels.set(encoded, { title: `${key}=${value}`, value: encoded })
      }
    }
  }
  return [
    { title: t('无标签'), value: 'none' },
    ...Array.from(labels.values()).sort((left, right) => left.title.localeCompare(right.title, 'zh-CN')),
  ]
})
const filtersActive = computed(() => Boolean(search.value.trim() || filterAgent.value || filterLabel.value))
const filteredWorkflows = computed(() => {
  const query = search.value.trim().toLocaleLowerCase()
  const selectedAgent = agents.value.find(agent => agent.id === filterAgent.value)
  return workflows.value.filter((workflow) => {
    if (filterAgent.value) {
      if (selectedAgent && workflow.steps.some(step =>
        (step.agentIds.length > 0 && !step.agentIds.includes(selectedAgent.id))
        || Object.entries(step.labels).some(([key, value]) => selectedAgent.labels[key] !== value))) return false
    }
    const stepLabels = workflow.steps.flatMap(step => Object.entries(step.labels))
    if (filterLabel.value === 'none' && stepLabels.length) return false
    if (filterLabel.value && filterLabel.value !== 'none') {
      const [key, value] = JSON.parse(filterLabel.value) as [string, string]
      if (!workflow.steps.some(step => step.labels[key] === value)) return false
    }
    if (!query) return true
    return [workflow.name, workflow.description, workflow.id, ...workflow.steps.map(step => step.name)]
      .some(value => value?.toLocaleLowerCase().includes(query))
  })
})
const loading = ref(false)
const error = ref('')
const pendingId = ref<string | null>(null)
const formOpen = ref(false)
const editingWorkflow = ref<WorkflowView | null>(null)
const previewTarget = ref<WorkflowView | null>(null)
const preview = ref<JobSchedulePreview | null>(null)
const previewLoading = ref(false)
const previewError = ref<string | null>(null)
const previewOpen = computed({
  get: () => previewTarget.value !== null,
  set: (visible: boolean) => { if (!visible) previewTarget.value = null },
})
watch(previewTarget, async (workflow, _previous, onCleanup) => {
  if (!workflow) return
  let active = true
  onCleanup(() => { active = false })
  preview.value = null
  previewError.value = null
  previewLoading.value = true
  try {
    const result = await workflowsApi.schedulePreview(workflow.id)
    if (active) preview.value = result
  } catch (err) {
    if (active) previewError.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (active) previewLoading.value = false
  }
})
const deleteTarget = ref<WorkflowView | null>(null)
const deleting = ref(false)
const deleteOpen = computed({
  get: () => deleteTarget.value !== null,
  set: (visible: boolean) => { if (!visible) deleteTarget.value = null },
})
const notice = ref({ open: false, message: '', color: 'success' })

function notify(message: string, color = 'success') {
  notice.value = { open: true, message, color }
}

function resetFilters() {
  search.value = ''
  filterAgent.value = null
  filterLabel.value = null
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    workflows.value = await workflowsApi.list()
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

function openCreate() {
  editingWorkflow.value = null
  formOpen.value = true
}

function openEdit(workflow: WorkflowView) {
  editingWorkflow.value = workflow
  formOpen.value = true
}

async function trigger(workflow: WorkflowView) {
  pendingId.value = workflow.id
  try {
    const result = await workflowsApi.trigger(workflow.id)
    notify(`已触发「${workflow.name}」，工作流记录 ${result.workflowRunId.slice(0, 8)}`)
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    pendingId.value = null
  }
}

async function setEnabled(workflow: WorkflowView, enabled: boolean) {
  pendingId.value = workflow.id
  try {
    await workflowsApi.setEnabled(workflow.id, enabled)
    await load()
    notify(enabled ? t('工作流已启用') : t('工作流已停用'))
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    pendingId.value = null
  }
}

async function removeWorkflow() {
  if (!deleteTarget.value) return
  deleting.value = true
  try {
    await workflowsApi.remove(deleteTarget.value.id)
    deleteTarget.value = null
    await load()
    notify(t('工作流已删除'))
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    deleting.value = false
  }
}

onMounted(async () => {
  await load()
  try {
    agents.value = await agentsApi.list()
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  }
})
</script>

<style scoped>
.workflow-search-filter {
  flex: 1 1 260px;
  max-width: 380px;
}

.workflow-list-filter {
  flex: 1 1 220px;
  max-width: 320px;
}
</style>
