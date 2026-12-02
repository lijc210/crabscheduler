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
    <ResponsiveTable label="执行记录列表">
      <thead>
        <tr>
          <th class="text-left">任务</th>
          <th class="text-left">状态</th>
          <th class="text-left">触发</th>
          <th class="text-left">节点</th>
          <th class="text-left">开始时间</th>
          <th class="text-left">耗时</th>
          <th class="text-left">退出码</th>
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
          <td role="cell" data-label="节点" class="mono text-caption text-medium-emphasis">
            {{ (run.agentId ?? run.targetAgentId)?.slice(0, 8) ?? '—' }}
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
        </tr>
        <tr v-if="!loading && runs.length === 0" role="row">
          <td colspan="7" role="cell">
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
</template>

<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'

import { agentsApi, jobsApi, runsApi } from '@/api'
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
  offset.value = next
  void load()
}

function openRun(run: JobRun) {
  selectedRun.value = run
  runDialogOpen.value = true
}

watch([filterJob, filterAgent, filterStatus], () => {
  offset.value = 0
  void load()
})

// 两类记录共用同一个组件实例，切换标签不会重新挂载，因此这里重置分页与任务
// 筛选（两类任务互不相交）并主动重新拉取，否则列表会停留在上一个标签的数据。
watch(isDaemonView, () => {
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
