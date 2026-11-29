<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">任务管理</h1>
      <div class="page-subtitle">定义调度规则与执行命令，任务由在线节点认领执行</div>
    </div>
    <div class="d-flex flex-wrap align-center ga-2">
      <v-btn v-if="canWriteWorkspace" color="primary" prepend-icon="mdi-plus" @click="openCreate">
        新建任务
      </v-btn>
    </div>
  </div>

  <v-tabs class="mb-4" color="primary" aria-label="任务类型">
    <v-tab to="/jobs">任务管理</v-tab>
    <v-tab to="/workflows">工作流管理</v-tab>
  </v-tabs>

  <v-alert
    v-if="error"
    type="error"
    variant="tonal"
    class="mb-5"
    closable
    @click:close="error = null"
  >
    {{ error }}
  </v-alert>

  <v-card class="surface-card">
    <v-card-text class="d-flex flex-wrap align-center ga-3">
      <v-text-field v-model="search" label="搜索任务" placeholder="名称、描述或命令"
        prepend-inner-icon="mdi-magnify" clearable density="compact" variant="outlined" hide-details class="job-search-filter" />
      <v-autocomplete v-model="filterAgent" :items="agentOptions" label="节点任务" clearable
        placeholder="输入名称或主机名搜索" no-data-text="没有匹配的节点"
        density="compact" variant="outlined" hide-details class="job-list-filter" />
      <v-select v-model="filterLabel" :items="labelOptions" label="标签任务" placeholder="全部标签" clearable
        density="compact" variant="outlined" hide-details class="job-list-filter" />
      <span v-if="!loading && !error" class="text-caption text-medium-emphasis">显示 {{ filteredJobs.length }} / {{ jobs.length }} 个任务</span>
      <v-btn v-if="filtersActive" variant="text" size="small" @click="resetFilters">清除筛选</v-btn>
    </v-card-text>
    <ResponsiveTable label="任务列表">
      <thead>
        <tr>
          <th class="text-left">任务</th>
          <th class="text-left">调度</th>
          <th class="text-left">启用</th>
          <th class="text-left">下次运行</th>
          <th class="text-left">并发 / 超时</th>
          <th class="text-right">操作</th>
        </tr>
      </thead>
      <tbody role="rowgroup">
        <tr v-for="job in filteredJobs" :key="job.id" role="row">
          <td role="cell" class="job-name-cell">
            <router-link
              :to="`/jobs/${job.id}`"
              class="text-decoration-none font-weight-medium"
            >
              {{ job.name }}
            </router-link>
            <div class="text-caption text-medium-emphasis mono text-truncate">
              {{ job.scriptPath || scriptLabel(job.command) }}
            </div>
            <div v-if="job.description" class="text-caption text-medium-emphasis">
              {{ job.description }}
            </div>
            <v-chip v-if="filterAgent" size="x-small" variant="tonal" class="mt-1">
              {{ job.agentIds.length ? '指定节点' : Object.keys(job.labels).length ? '按标签匹配' : '不限节点' }}
            </v-chip>
          </td>
          <td role="cell" data-label="调度">
            <div>
              <v-chip size="small" variant="tonal" color="secondary" label>
                {{ job.resident ? '常驻任务' : scheduleLabel(job.scheduleKind) }}
              </v-chip>
              <div class="text-caption text-medium-emphasis mt-1 mono">
                {{ job.resident ? '异常退出自动重启' : job.scheduleExpr || '—' }}
              </div>
            </div>
          </td>
          <td role="cell" data-label="启用">
            <v-switch
              :model-value="job.enabled"
              color="primary"
              density="compact"
              hide-details
              :aria-label="`启用任务 ${job.name}`"
              :disabled="!canWriteWorkspace || pendingId === job.id"
              @update:model-value="(value) => toggleEnabled(job, value === true)"
            />
          </td>
          <td role="cell" data-label="下次运行" class="text-medium-emphasis">
            <div v-if="job.enabled">
              <div>{{ formatDateTime(job.nextRunAt) }}</div>
              <div class="text-caption">{{ formatRelative(job.nextRunAt) }}</div>
            </div>
            <span v-else>已暂停</span>
          </td>
          <td role="cell" data-label="并发 / 超时" class="text-medium-emphasis">
            {{ job.maxConcurrency }} / {{ job.timeoutSecs }}s
          </td>
          <td role="cell" class="text-right">
            <v-tooltip text="查看任务计划" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-calendar-clock-outline"
                  variant="text"
                  size="small"
                  aria-label="查看任务计划"
                  @click="previewTarget = job"
                />
              </template>
            </v-tooltip>
            <v-tooltip v-if="canWriteWorkspace" text="立即运行" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-play-circle-outline"
                  variant="text"
                  size="small"
                  color="primary"
                  aria-label="立即运行"
                  :loading="pendingId === job.id"
                  @click="trigger(job)"
                />
              </template>
            </v-tooltip>
            <v-tooltip v-if="canWriteWorkspace" text="编辑" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-pencil-outline"
                  variant="text"
                  size="small"
                  aria-label="编辑任务"
                  @click="openEdit(job)"
                />
              </template>
            </v-tooltip>
            <v-tooltip v-if="canWriteWorkspace" text="删除" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-delete-outline"
                  variant="text"
                  size="small"
                  color="error"
                  aria-label="删除任务"
                  @click="deleteTarget = job"
                />
              </template>
            </v-tooltip>
          </td>
        </tr>
        <tr v-if="!loading && filteredJobs.length === 0" role="row">
          <td colspan="6" role="cell">
            <div class="empty-hint">
              <v-icon icon="mdi-calendar-plus" size="40" class="mb-3" />
              <div class="text-subtitle-1 mb-1">{{ filtersActive ? '没有匹配当前筛选的任务' : '还没有任务' }}</div>
              <div v-if="canWriteWorkspace && !filtersActive" class="mb-4">创建第一个任务，让调度器替你跑起来。</div>
              <v-btn v-if="canWriteWorkspace && !filtersActive" color="primary" prepend-icon="mdi-plus" @click="openCreate">
                新建任务
              </v-btn>
            </div>
          </td>
        </tr>
      </tbody>
    </ResponsiveTable>
  </v-card>

  <JobFormDialog v-model="formOpen" :job="editingJob" @saved="handleSaved" />

  <v-dialog v-model="previewOpen" max-width="520" aria-labelledby="schedule-preview-title">
    <v-card>
      <v-card-title id="schedule-preview-title" class="pt-5 px-6">执行时间预览</v-card-title>
      <v-card-text class="px-6">
        <div class="font-weight-medium">{{ previewTarget?.name }}</div>
        <div v-if="previewTarget" class="text-caption text-medium-emphasis mb-4">
          {{ scheduleText(previewTarget) }}
        </div>
        <v-progress-linear v-if="previewLoading" indeterminate aria-label="正在加载执行时间" />
        <v-alert v-else-if="previewError" variant="tonal" type="error" density="compact">
          {{ previewError }}
        </v-alert>
        <template v-else-if="preview">
          <p v-if="!preview.enabled">任务已暂停，不会自动触发。</p>
          <p v-else-if="previewTarget?.scheduleKind === 'manual'">此任务仅手动触发，没有计划时间。</p>
          <p v-else-if="!preview.runTimes.length">没有未来的计划触发时间。</p>
          <template v-else>
            <p class="text-caption text-medium-emphasis mb-2">
              以下为预计触发时间（浏览器本地时间），实际执行受节点与并发限制影响。
            </p>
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
        <v-btn variant="text" @click="previewOpen = false">关闭</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="deleteOpen" max-width="480">
    <v-card>
      <v-card-title class="pt-5 px-6">删除任务</v-card-title>
      <v-card-text class="px-6">
        确认删除
        <strong>{{ deleteTarget?.name }}</strong>
        ？删除后不再调度，任务会从列表和统计中消失，但执行记录会保留，仍可查看。
        <v-checkbox
          v-model="purgeOnDelete"
          class="mt-4"
          density="compact"
          hide-details
          :disabled="deleting"
          color="error"
          label="同时删除全部执行记录与日志（不可恢复）"
        />
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="deleting" @click="deleteTarget = null">取消</v-btn>
        <v-btn color="error" :loading="deleting" @click="confirmDelete">
          {{ purgeOnDelete ? '彻底删除' : '删除' }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-snackbar
    v-model="snackbar.open"
    :color="snackbar.color"
    timeout="2500"
    location="bottom right"
  >
    {{ snackbar.message }}
  </v-snackbar>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'

import { agentsApi, jobsApi } from '@/api'
import { canWriteWorkspace } from '@/api/auth'
import JobFormDialog from '@/components/JobFormDialog.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import type { AgentOverview, JobSchedulePreview, JobView } from '@/types'
import { formatDateTime, formatRelative, scheduleLabel, scheduleText, scriptLabel } from '@/utils/format'

const jobs = ref<JobView[]>([])
const loading = ref(false)
const error = ref<string | null>(null)
const pendingId = ref<string | null>(null)
const filterAgent = ref<string | null>(null)
const search = ref('')
const filterLabel = ref<string | null>(null)
const agents = ref<AgentOverview[]>([])
const agentOptions = computed(() => [
  { title: '全部节点', value: '' },
  ...agents.value.map((agent) => ({ title: `${agent.name} · ${agent.hostname}`, value: agent.id })),
])
const labelOptions = computed(() => {
  const labels = new Map<string, { title: string; value: string }>()
  for (const job of jobs.value) {
    for (const [key, value] of Object.entries(job.labels)) {
      const encoded = JSON.stringify([key, value])
      labels.set(encoded, { title: `${key}=${value}`, value: encoded })
    }
  }
  return [
    { title: '无标签', value: 'none' },
    ...Array.from(labels.values()).sort((left, right) => left.title.localeCompare(right.title, 'zh-CN')),
  ]
})
const filtersActive = computed(() => Boolean(filterAgent.value || search.value?.trim() || filterLabel.value))
const filteredJobs = computed(() => {
  const query = search.value?.trim().toLocaleLowerCase() ?? ''
  return jobs.value.filter((job) => {
    if (filterLabel.value === 'none' && Object.keys(job.labels).length > 0) return false
    if (filterLabel.value && filterLabel.value !== 'none') {
      const [key, value] = JSON.parse(filterLabel.value) as [string, string]
      if (job.labels[key] !== value) return false
    }
    if (!query) return true
    return [job.name, job.description, job.scriptPath, job.command, job.id]
      .some((value) => value?.toLocaleLowerCase().includes(query))
  })
})
let listRequest = 0

const formOpen = ref(false)
const editingJob = ref<JobView | null>(null)

const previewTarget = ref<JobView | null>(null)
const preview = ref<JobSchedulePreview | null>(null)
const previewLoading = ref(false)
const previewError = ref<string | null>(null)
const previewOpen = computed({
  get: () => previewTarget.value !== null,
  set: (value: boolean) => {
    if (!value) previewTarget.value = null
  },
})

watch(previewTarget, async (job, _previous, onCleanup) => {
  if (!job) return
  let active = true
  onCleanup(() => { active = false })
  preview.value = null
  previewError.value = null
  previewLoading.value = true
  try {
    const result = await jobsApi.schedulePreview(job.id)
    if (active) preview.value = result
  } catch (err) {
    if (active) previewError.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (active) previewLoading.value = false
  }
})

const deleteTarget = ref<JobView | null>(null)
const deleting = ref(false)
/// Opt-in: deleting a job keeps its history unless this is checked.
const purgeOnDelete = ref(false)

const snackbar = reactive({
  open: false,
  message: '',
  color: 'success',
})

const deleteOpen = computed({
  get: () => deleteTarget.value !== null,
  set: (value: boolean) => {
    if (!value) {
      deleteTarget.value = null
      purgeOnDelete.value = false
    }
  },
})

async function load() {
  const request = ++listRequest
  loading.value = true
  error.value = null
  try {
    const result = await jobsApi.list(filterAgent.value || undefined)
    if (request === listRequest) jobs.value = result
  } catch (err) {
    if (request === listRequest) error.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (request === listRequest) loading.value = false
  }
}

function notify(message: string, color = 'success') {
  snackbar.message = message
  snackbar.color = color
  snackbar.open = true
}

function resetFilters() {
  search.value = ''
  filterLabel.value = null
  filterAgent.value = null
}

function openCreate() {
  editingJob.value = null
  formOpen.value = true
}

function openEdit(job: JobView) {
  editingJob.value = job
  formOpen.value = true
}

async function handleSaved() {
  deleteTarget.value = null
  await load()
  notify('任务已保存')
}

async function trigger(job: JobView) {
  pendingId.value = job.id
  try {
    const { runIds } = await jobsApi.trigger(job.id)
    notify(`已触发「${job.name}」，${runIds?.length ?? 1} 条执行已入队`)
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    pendingId.value = null
  }
}

async function toggleEnabled(job: JobView, enabled: boolean) {
  try {
    const updated = await jobsApi.update(job.id, { enabled })
    const index = jobs.value.findIndex((item) => item.id === job.id)
    if (index >= 0) jobs.value[index] = updated
    notify(enabled ? '任务已启用' : '任务已暂停')
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  }
}

async function confirmDelete() {
  if (!deleteTarget.value) return
  deleting.value = true
  const purge = purgeOnDelete.value
  try {
    await jobsApi.remove(deleteTarget.value.id, purge)
    deleteTarget.value = null
    purgeOnDelete.value = false
    await load()
    notify(purge ? '任务及执行记录已删除' : '任务已删除，执行记录已保留')
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    deleting.value = false
  }
}

watch(filterAgent, () => {
  jobs.value = []
  void load()
})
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
.job-list-filter {
  flex: 1 1 220px;
  max-width: 320px;
}

.job-search-filter {
  flex: 1 1 260px;
  max-width: 380px;
}

.job-name-cell {
  max-width: 420px;
}

@media (max-width: 959.98px) {
  .job-name-cell .text-truncate {
    overflow-wrap: anywhere;
    white-space: normal;
  }
}
</style>
