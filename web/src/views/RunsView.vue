<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">{{ pageTitle }}</h1>
      <div class="page-subtitle">{{ recordKindLabel }}的运行历史，点击行查看输出详情</div>
    </div>
    <div class="d-flex align-center flex-wrap ga-2">
      <RefreshIntervalSelect v-model="refreshSecs" />
      <v-btn variant="outlined" prepend-icon="mdi-refresh" :loading="loading" @click="load">
        刷新
      </v-btn>
    </div>
  </div>

  <RunNavTabs />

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

  <v-card class="surface-card mb-5">
    <v-card-text class="d-flex flex-wrap ga-3 align-center">
      <v-autocomplete
        v-model="filterJob"
        :items="jobOptions"
        item-title="title"
        item-value="value"
        label="任务"
        placeholder="输入任务名称搜索"
        no-data-text="没有匹配的任务"
        density="compact"
        variant="outlined"
        hide-details
        class="run-filter run-filter-job"
      />
      <v-select
        v-model="filterAgent"
        :items="agentOptions"
        label="节点"
        density="compact"
        variant="outlined"
        hide-details
        class="run-filter"
      />
      <v-select
        v-model="filterStatus"
        :items="statusOptions"
        item-title="title"
        item-value="value"
        label="状态"
        density="compact"
        variant="outlined"
        hide-details
        class="run-filter"
      />
    </v-card-text>
  </v-card>

  <v-card class="surface-card">
    <div v-if="canWriteWorkspace && selectedIds.length" class="bulk-bar d-flex flex-wrap align-center ga-2 px-5 pt-4">
      <v-icon icon="mdi-check-circle-outline" color="primary" size="18" />
      <span class="text-body-2">已选 {{ selectedIds.length }} 条</span>
      <v-btn size="small" variant="text" @click="clearSelection">取消选择</v-btn>
      <v-spacer />
      <v-btn size="small" color="error" variant="tonal" prepend-icon="mdi-delete-sweep-outline"
        @click="bulkDeleteOpen = true">批量删除</v-btn>
    </div>
    <ResponsiveTable label="执行记录列表">
      <thead>
        <tr>
          <th v-if="canWriteWorkspace" class="text-left run-select-cell">
            <v-checkbox-btn
              density="compact"
              :model-value="allSelected"
              :indeterminate="someSelected"
              :disabled="selectableRuns.length === 0"
              aria-label="选择本页可删除的记录"
              @update:model-value="toggleAll"
            />
          </th>
          <th class="text-left">任务</th>
          <th class="text-left">状态</th>
          <th class="text-left">触发</th>
          <th class="text-left">节点</th>
          <th class="text-left">开始时间</th>
          <th class="text-left">耗时</th>
          <th class="text-left">退出码</th>
          <th v-if="canWriteWorkspace" class="text-left">操作</th>
        </tr>
      </thead>
      <tbody role="rowgroup">
        <tr
          v-for="run in runs"
          :key="run.id"
          class="hover-row"
          role="row"
          tabindex="0"
          @click="openRun(run)"
          @keydown.enter.self="openRun(run)"
        >
          <td v-if="canWriteWorkspace" role="cell" class="run-select-cell" @click.stop>
            <v-checkbox-btn
              density="compact"
              :model-value="selectedIds.includes(run.id)"
              :disabled="!isDeletable(run)"
              :aria-label="`选择执行记录 ${run.id}`"
              @update:model-value="toggleRow(run)"
            />
          </td>
          <td role="cell">
            <router-link
              :to="`/jobs/${run.jobId}`"
              class="text-decoration-none font-weight-medium"
              @click.stop
            >
              {{ run.jobName ?? run.jobId }}
            </router-link>
            <div class="text-caption text-medium-emphasis mono">{{ run.id.slice(0, 8) }}</div>
          </td>
          <td role="cell" data-label="状态">
            <StatusChip :status="run.status" />
            <div v-if="run.attempt > 1" class="text-caption text-medium-emphasis">第 {{ run.attempt }} 次</div>
          </td>
          <td role="cell" data-label="触发" class="text-medium-emphasis">{{ triggerLabel(run.trigger) }}</td>
          <td role="cell" data-label="节点" class="text-medium-emphasis"
            :title="run.agentId ?? run.targetAgentId ?? undefined">
            {{ agentLabel(run) }}
          </td>
          <td role="cell" data-label="开始时间" class="text-medium-emphasis">{{ formatDateTime(run.startedAt) }}</td>
          <td role="cell" data-label="耗时" class="text-medium-emphasis">{{ formatDuration(run.durationMs) }}</td>
          <td role="cell" data-label="退出码" class="mono text-medium-emphasis">
            <div>
              <span>{{ run.exitCode ?? '—' }}</span>
              <v-btn class="mobile-run-action" size="small" variant="text" prepend-icon="mdi-text-box-outline"
                @click.stop="openRun(run)">查看输出</v-btn>
            </div>
          </td>
          <td v-if="canWriteWorkspace" role="cell" data-label="操作">
            <v-btn icon="mdi-delete-outline" variant="text" size="small" color="error"
              :disabled="run.status === 'queued' || run.status === 'running'"
              :aria-label="`删除执行记录 ${run.id}`"
              :title="run.status === 'queued' || run.status === 'running'
                ? '请先取消或等待执行结束后再删除'
                : '删除这条执行记录及其输出'"
              @click.stop="openDelete(run)" />
          </td>
        </tr>
        <tr v-if="!loading && runs.length === 0" role="row">
          <td :colspan="canWriteWorkspace ? 9 : 7" role="cell">
            <div class="empty-hint">没有符合条件的{{ recordKindLabel }}记录。</div>
          </td>
        </tr>
      </tbody>
    </ResponsiveTable>

    <v-card-actions class="px-5 pb-4">
      <span class="text-caption text-medium-emphasis">
        第 {{ page }} / {{ pages }} 页 · 共 {{ total }} 条
      </span>
      <v-spacer />
      <v-btn
        icon="mdi-chevron-left"
        aria-label="上一页"
        variant="text"
        size="small"
        :disabled="offset === 0"
        @click="goPage(-1)"
      />
      <v-btn
        icon="mdi-chevron-right"
        aria-label="下一页"
        variant="text"
        size="small"
        :disabled="offset + limit >= total"
        @click="goPage(1)"
      />
    </v-card-actions>
  </v-card>

  <RunDetailDialog v-model="runDialogOpen" :run="selectedRun" />

  <v-dialog v-model="deleteOpen" max-width="460" :persistent="deleting">
    <v-card class="surface-card">
      <v-card-title class="px-5 pt-5">删除执行记录？</v-card-title>
      <v-card-text class="px-5 text-medium-emphasis">
        <p class="text-body-2 mb-2">
          任务「{{ runToDelete?.jobName ?? runToDelete?.jobId }}」· {{ runToDelete?.id.slice(0, 8) }}<br />
          {{ runToDelete ? formatDateTime(runToDelete.startedAt) : '' }}
        </p>
        <p class="text-body-2">删除后该记录及其输出日志将永久消失，无法恢复。</p>
      </v-card-text>
      <v-card-actions class="px-5 pb-4">
        <v-spacer />
        <v-btn variant="text" :disabled="deleting" @click="deleteOpen = false">取消</v-btn>
        <v-btn color="error" variant="tonal" :loading="deleting" @click="confirmDelete">删除</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="bulkDeleteOpen" max-width="480" :persistent="bulkDeleting">
    <v-card class="surface-card">
      <v-card-title class="px-5 pt-5">批量删除 {{ selectedIds.length }} 条执行记录？</v-card-title>
      <v-card-text class="px-5 text-medium-emphasis">
        <p class="text-body-2 mb-2">删除后这些记录及其输出日志将永久消失，无法恢复。</p>
        <p class="text-body-2">排队中或运行中的记录会自动跳过，不会中断正在执行的任务。</p>
      </v-card-text>
      <v-card-actions class="px-5 pb-4">
        <v-spacer />
        <v-btn variant="text" :disabled="bulkDeleting" @click="bulkDeleteOpen = false">取消</v-btn>
        <v-btn color="error" variant="tonal" :loading="bulkDeleting" @click="confirmBulkDelete">
          删除 {{ selectedIds.length }} 条
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-snackbar v-model="snackbar.open" :color="snackbar.color" timeout="3000" location="bottom right">
    {{ snackbar.message }}
  </v-snackbar>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { useRoute } from 'vue-router'

import { agentsApi, jobsApi, runsApi } from '@/api'
import { canWriteWorkspace } from '@/api/auth'
import RefreshIntervalSelect from '@/components/RefreshIntervalSelect.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import RunDetailDialog from '@/components/RunDetailDialog.vue'
import RunNavTabs from '@/components/RunNavTabs.vue'
import StatusChip from '@/components/StatusChip.vue'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import type { AgentOverview, JobRun, JobView, RunStatus } from '@/types'
import { formatDateTime, formatDuration, triggerLabel } from '@/utils/format'

const runs = ref<JobRun[]>([])
const total = ref(0)
const loading = ref(false)
const error = ref<string | null>(null)

const limit = 25
const offset = ref(0)
const page = computed(() => Math.floor(offset.value / limit) + 1)
const pages = computed(() => Math.max(1, Math.ceil(total.value / limit)))

const filterStatus = ref('')
const filterJob = ref('')
const filterAgent = ref('')
const route = useRoute()

/// 常驻任务记录与定时任务记录共用本视图，只按任务类型区分数据。
const isDaemonView = computed(() => route.name === 'daemon-runs')
const recordKindLabel = computed(() => (isDaemonView.value ? '常驻任务' : '定时任务'))
/// Matches the tab that is selected, and the route meta used by the app bar.
const pageTitle = computed(() => `${recordKindLabel.value}记录`)

const jobs = ref<JobView[]>([])
const agents = ref<AgentOverview[]>([])

const selectedRun = ref<JobRun | null>(null)
const runDialogOpen = ref(false)

const runToDelete = ref<JobRun | null>(null)
const deleteOpen = ref(false)
const deleting = ref(false)

// Bulk deletion: only finished rows are selectable, and the selection is
// pruned on every load so an auto-refresh cannot keep a vanished row selected.
const selectedIds = ref<string[]>([])
const bulkDeleteOpen = ref(false)
const bulkDeleting = ref(false)
const selectableRuns = computed(() => runs.value.filter(isDeletable))
const allSelected = computed(
  () => selectableRuns.value.length > 0 && selectableRuns.value.every((run) => selectedIds.value.includes(run.id)),
)
const someSelected = computed(
  () => !allSelected.value && selectableRuns.value.some((run) => selectedIds.value.includes(run.id)),
)
const snackbar = reactive({ open: false, message: '', color: 'success' as 'success' | 'error' })

function notify(message: string, color: 'success' | 'error' = 'success') {
  snackbar.message = message
  snackbar.color = color
  snackbar.open = true
}

const statusOptions = [
  { title: '全部状态', value: '' },
  { title: '排队中', value: 'queued' },
  { title: '运行中', value: 'running' },
  { title: '成功', value: 'succeeded' },
  { title: '失败', value: 'failed' },
  { title: '超时', value: 'timeout' },
  { title: '已取消', value: 'canceled' },
]

const jobOptions = computed(() => [
  { title: '全部任务', value: '' },
  // 只列出与当前标签同类型的任务，避免选中后必然得到空列表。
  ...jobs.value
    .filter((job) => job.resident === isDaemonView.value)
    .map((job) => ({ title: job.name, value: job.id })),
])
const agentNames = computed(
  () => new Map(agents.value.map((agent) => [agent.id, agent.name])),
)
/** Node name for the assigned (or still targeted) node, else a short id. */
function agentLabel(run: JobRun) {
  const id = run.agentId ?? run.targetAgentId
  if (!id) return '—'
  return agentNames.value.get(id) ?? id.slice(0, 8)
}
const agentOptions = computed(() => {
  const options = [
    { title: '全部节点', value: '' },
    ...agents.value.map((agent) => ({ title: `${agent.name} · ${agent.hostname}`, value: agent.id })),
  ]
  if (filterAgent.value && !options.some((option) => option.value === filterAgent.value)) {
    options.push({ title: filterAgent.value, value: filterAgent.value })
  }
  return options
})

watch(() => [route.query.agentId, route.query.status], ([agentId, status]) => {
  filterAgent.value = typeof agentId === 'string' ? agentId : ''
  filterStatus.value = statusOptions.find((option) => option.value === status)?.value ?? ''
}, { immediate: true })

let requestId = 0

async function load() {
  const id = ++requestId
  loading.value = true
  error.value = null
  try {
    const result = await runsApi.list({
      jobId: filterJob.value || undefined,
      agentId: filterAgent.value || undefined,
      status: filterStatus.value as RunStatus | '',
      resident: isDaemonView.value,
      limit,
      offset: offset.value,
    })
    if (id !== requestId) return
    runs.value = result.items
    total.value = result.total
    if (selectedIds.value.length) {
      const deletable = new Set(result.items.filter(isDeletable).map((run) => run.id))
      selectedIds.value = selectedIds.value.filter((id) => deletable.has(id))
    }
  } catch (err) {
    if (id === requestId) error.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (id === requestId) loading.value = false
  }
}

async function loadJobs() {
  try {
    jobs.value = await jobsApi.list()
  } catch {
    // The job filter is a convenience; failures are surfaced by `load`.
  }
}

function goPage(delta: number) {
  const next = offset.value + delta * limit
  if (next < 0) return
  clearSelection()
  offset.value = next
  void load()
}

function openRun(run: JobRun) {
  selectedRun.value = run
  runDialogOpen.value = true
}

/// Queued and running rows must not be deleted: the agent still owns them.
function isDeletable(run: JobRun) {
  return run.status !== 'queued' && run.status !== 'running'
}

function toggleRow(run: JobRun) {
  selectedIds.value = selectedIds.value.includes(run.id)
    ? selectedIds.value.filter((id) => id !== run.id)
    : [...selectedIds.value, run.id]
}

function toggleAll(value: boolean | null) {
  const pageIds = selectableRuns.value.map((run) => run.id)
  selectedIds.value = value
    ? [...new Set([...selectedIds.value, ...pageIds])]
    : selectedIds.value.filter((id) => !pageIds.includes(id))
}

function clearSelection() {
  selectedIds.value = []
}

async function confirmBulkDelete() {
  const ids = [...selectedIds.value]
  if (!ids.length || bulkDeleting.value) return
  bulkDeleting.value = true
  try {
    const result = await runsApi.removeMany(ids)
    bulkDeleteOpen.value = false
    clearSelection()
    const skipped = [
      result.skippedActive ? `${result.skippedActive} 条排队中或运行中` : '',
      result.missing ? `${result.missing} 条已不存在` : '',
    ].filter(Boolean)
    notify(
      `已删除 ${result.deleted} 条执行记录${skipped.length ? `；跳过 ${skipped.join('、')}` : ''}`,
      result.deleted > 0 ? 'success' : 'error',
    )
    await reloadAfterDeletion()
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    bulkDeleting.value = false
  }
}

function openDelete(run: JobRun) {
  if (!canWriteWorkspace.value) return
  runToDelete.value = run
  deleteOpen.value = true
}

/// Reload, stepping back one page when the current page was emptied.
async function reloadAfterDeletion() {
  await load()
  if (runs.value.length === 0 && offset.value > 0) {
    offset.value = Math.max(0, offset.value - limit)
    await load()
  }
}

async function confirmDelete() {
  const run = runToDelete.value
  if (!run || deleting.value) return
  deleting.value = true
  try {
    await runsApi.remove(run.id)
    deleteOpen.value = false
    notify('执行记录已删除')
    await reloadAfterDeletion()
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    deleting.value = false
  }
}

watch([filterJob, filterAgent, filterStatus], () => {
  clearSelection()
  offset.value = 0
  void load()
})

// 两类记录共用同一个组件实例，切换标签不会重新挂载，因此这里重置分页与任务
// 筛选（两类任务互不相交）并主动重新拉取，否则列表会停留在上一个标签的数据。
watch(isDaemonView, () => {
  clearSelection()
  offset.value = 0
  runDialogOpen.value = false
  const hadJobFilter = filterJob.value !== ''
  filterJob.value = ''
  if (!hadJobFilter) void load()
})

onMounted(loadJobs)
onMounted(async () => {
  try {
    agents.value = await agentsApi.list()
  } catch {
    // Keep the node ID from the link usable if the node list fails to load.
  }
})
const refreshSecs = useAutoRefresh('runs', load, () => !loading.value)
</script>

<style scoped>
.run-select-cell {
  width: 48px;
  padding-inline: 0 !important;
}

@media (max-width: 599.98px) {
  .run-select-cell {
    width: auto;
  }
}

.run-filter {
  flex: 1 1 160px;
  max-width: 200px;
  min-width: 0;
}

.run-filter-job {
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
