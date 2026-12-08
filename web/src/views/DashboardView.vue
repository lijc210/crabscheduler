<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">{{ $t('调度总览') }}</h1>
      <div class="page-subtitle">{{ $t('任务、节点与近期执行情况') }}</div>
    </div>
    <div class="dashboard-controls d-flex align-center ga-2">
      <v-select
        v-model="recentRange"
        :items="recentRangeOptions"
        :label="$t('统计范围')"
        density="compact"
        variant="outlined"
        hide-details
        class="recent-range-select"
        @update:model-value="loadStatistics"
      />
      <RefreshIntervalSelect v-model="refreshSecs" />
      <v-btn
        variant="outlined"
        :loading="loading"
        class="dashboard-refresh-btn"
        :aria-label="$t('刷新总览')"
        :title="$t('刷新总览')"
        @click="load"
      >
        <v-icon icon="mdi-refresh" />
        <span class="d-none d-sm-inline ml-2">{{ $t('刷新') }}</span>
      </v-btn>
    </div>
  </div>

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

  <v-alert
    v-if="summary && summary.agentsOnline === 0 && summary.jobsEnabled > 0"
    type="warning"
    variant="tonal"
    class="mb-5"
    prepend-icon="mdi-alert-outline"
  >{{ $t('当前没有在线执行节点，定时任务会停留在队列中。') }}<template #append>
      <v-btn variant="text" size="small" to="/agents">{{ $t('查看节点') }}</v-btn>
    </template>
  </v-alert>

  <v-progress-linear
    v-if="loading && !summary"
    indeterminate
    color="primary"
    class="mb-5"
  />

  <v-row>
    <v-col v-for="stat in stats" :key="stat.label" cols="6" lg="3">
      <v-card class="stat-card">
        <v-card-text class="pa-3 pa-sm-5">
          <div class="d-flex align-start justify-space-between ga-2 ga-sm-4">
            <div>
              <div class="stat-label mb-2">{{ stat.label }}</div>
              <div class="stat-value">{{ stat.value }}</div>
              <div class="text-caption text-medium-emphasis mt-2">{{ stat.hint }}</div>
            </div>
            <span class="stat-icon d-none d-sm-inline-flex">
              <v-icon :icon="stat.icon" :color="stat.color" size="22" />
            </span>
          </div>
        </v-card-text>
      </v-card>
    </v-col>
  </v-row>

  <v-card class="surface-card mt-5 mb-5">
    <v-card-title class="d-flex align-center flex-wrap ga-3 px-5 pt-5">
      <span class="section-title">{{ $t('执行统计') }}</span>
      <span class="text-caption text-medium-emphasis">{{ rangeLabel }} · 共 {{ summary?.runsCount ?? 0 }} 次</span>
    </v-card-title>
    <v-card-text class="px-5 pb-5 pt-3">
      <div class="execution-stat-grid">
        <div v-for="stat in executionStats" :key="stat.label" class="execution-stat">
          <div class="text-caption text-medium-emphasis mb-2">{{ stat.label }}</div>
          <div class="execution-stat-value" :class="`text-${stat.color}`">{{ stat.value }}</div>
          <div v-if="stat.hint" class="text-caption text-medium-emphasis mt-1">{{ stat.hint }}</div>
        </div>
      </div>
      <div v-if="!summary || summary.runsCount === 0" class="text-caption text-medium-emphasis mt-4">{{ $t('当前统计范围内暂无执行记录。') }}</div>
    </v-card-text>
  </v-card>

  <v-row class="mt-1">
    <v-col cols="12" lg="8">
      <v-card class="surface-card h-100">
        <v-card-title class="d-flex align-center px-5 pt-5">
          <span class="section-title">{{ $t('最近运行') }}</span>
          <v-spacer />
          <v-btn variant="text" size="small" to="/runs" append-icon="mdi-arrow-right">{{ $t('全部记录') }}</v-btn>
        </v-card-title>

        <ResponsiveTable :label="$t('最近运行')">
          <thead>
            <tr>
              <th class="text-left">{{ $t('任务') }}</th>
              <th class="text-left">{{ $t('状态') }}</th>
              <th class="text-left">{{ $t('触发') }}</th>
              <th class="text-left">{{ $t('耗时') }}</th>
              <th class="text-left">{{ $t('入队时间') }}</th>
            </tr>
          </thead>
          <tbody role="rowgroup">
            <tr
              v-for="run in recentRuns"
              :key="run.id"
              class="hover-row"
              role="row"
              tabindex="0"
              @click="openRun(run)"
              @keydown.enter.self="openRun(run)"
            >
              <td role="cell">
                <div class="font-weight-medium">{{ run.jobName ?? '—' }}</div>
              </td>
              <td role="cell" :data-label="$t('状态')"><StatusChip :status="run.status" /></td>
              <td role="cell" :data-label="$t('触发')" class="text-medium-emphasis">{{ triggerLabel(run.trigger) }}</td>
              <td role="cell" :data-label="$t('耗时')" class="text-medium-emphasis">{{ formatDuration(run.durationMs) }}</td>
              <td role="cell" :data-label="$t('入队时间')" class="text-medium-emphasis">
                <div>
                  {{ formatRelative(run.queuedAt) }}
                  <v-btn class="mobile-run-action" size="small" variant="text" prepend-icon="mdi-text-box-outline"
                    @click.stop="openRun(run)">{{ $t('查看输出') }}</v-btn>
                </div>
              </td>
            </tr>
            <tr v-if="!loading && recentRuns.length === 0" role="row">
              <td colspan="5" role="cell">
                <div class="empty-hint">{{ $t('还没有执行记录。创建任务后手动触发或等待调度器分发。') }}</div>
              </td>
            </tr>
          </tbody>
        </ResponsiveTable>
      </v-card>
    </v-col>
    <v-col cols="12" lg="4">
      <v-card class="surface-card h-100">
        <v-card-title class="px-5 pt-5">
          <div>
            <div class="section-title">{{ $t('最耗时任务排行') }}</div>
            <div class="text-caption text-medium-emphasis mt-1">{{ rangeLabel }} · 按平均单次耗时排序</div>
          </div>
        </v-card-title>
        <v-card-text class="px-5 pt-3">
          <div v-if="summary?.slowTasks.length" class="slow-task-list">
            <div v-for="(task, index) in summary.slowTasks" :key="`${task.jobName}-${index}`" class="slow-task-row">
              <v-avatar size="30" color="primary" variant="tonal" class="font-weight-bold">
                {{ index + 1 }}
              </v-avatar>
              <div class="flex-grow-1 min-width-0">
                <div class="font-weight-medium text-truncate">{{ task.jobName }}</div>
                <div class="text-caption text-medium-emphasis">
                  平均 {{ formatDuration(Math.round(task.averageDurationMs)) }}
                  <span class="mx-1">·</span>
                  最长 {{ formatDuration(task.maxDurationMs) }}
                </div>
              </div>
              <div class="text-caption text-medium-emphasis text-no-wrap">{{ task.runs }} 次执行</div>
            </div>
          </div>
          <div v-else class="text-caption text-medium-emphasis py-2">{{ $t('当前统计范围内暂无已完成且有耗时记录的任务。') }}</div>
        </v-card-text>
      </v-card>
    </v-col>
  </v-row>

  <RunDetailDialog v-model="runDialogOpen" :run="selectedRun" />
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'

import { dashboardApi, runsApi } from '@/api'
import RefreshIntervalSelect from '@/components/RefreshIntervalSelect.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import RunDetailDialog from '@/components/RunDetailDialog.vue'
import StatusChip from '@/components/StatusChip.vue'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import type { DashboardSummary, JobRun } from '@/types'
import { formatDuration, formatRelative, triggerLabel } from '@/utils/format'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const summary = ref<DashboardSummary | null>(null)
const recentRuns = ref<JobRun[]>([])
const recentRange = ref(24)
const recentRangeOptions = computed(() => [
  { title: t('最近 24 小时'), value: 24 },
  { title: t('最近 7 天'), value: 168 },
  { title: t('最近 30 天'), value: 720 },
  { title: t('不限时间'), value: 0 },
])
const rangeLabel = computed(() => recentRangeOptions.value.find((item) => item.value === recentRange.value)?.title ?? '')
const loading = ref(false)
const error = ref<string | null>(null)

const selectedRun = ref<JobRun | null>(null)
const runDialogOpen = ref(false)

async function load() {
  loading.value = true
  error.value = null
  try {
    const [summaryData, runsPage] = await Promise.all([
      dashboardApi.summary(recentRange.value),
      runsApi.list({ limit: 8 }),
    ])
    summary.value = summaryData
    recentRuns.value = runsPage.items
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

function openRun(run: JobRun) {
  selectedRun.value = run
  runDialogOpen.value = true
}

const stats = computed(() => {
  const data = summary.value
  return [
    {
      label: t('任务总数'),
      value: data?.jobsTotal ?? 0,
      hint: `${data?.jobsEnabled ?? 0} 个已启用`,
      icon: 'mdi-calendar-clock',
      color: 'primary',
    },
    {
      label: t('在线节点'),
      value: data?.agentsOnline ?? 0,
      hint: `共 ${data?.agentsTotal ?? 0} 个节点`,
      icon: 'mdi-server-network',
      color: 'success',
    },
    {
      label: t('排队中'),
      value: data?.runsQueued ?? 0,
      hint: t('等待执行节点领取'),
      icon: 'mdi-timer-sand',
      color: 'warning',
    },
    {
      label: t('运行中'),
      value: data?.runsRunning ?? 0,
      hint: t('当前正在执行'),
      icon: 'mdi-progress-clock',
      color: 'info',
    },
  ]
})

const executionStats = computed(() => {
  const data = summary.value
  return [
    { label: t('成功'), value: data?.runsSucceeded ?? 0, color: 'success', hint: '' },
    { label: t('失败'), value: data?.runsFailed ?? 0, color: 'error', hint: '' },
    { label: t('超时'), value: data?.runsTimeout ?? 0, color: 'warning', hint: '' },
    { label: t('已取消'), value: data?.runsCanceled ?? 0, color: 'secondary', hint: '' },
    {
      label: t('成功率'),
      value: `${(data?.successRate ?? 0).toFixed(1)}%`,
      color: 'primary',
      hint: t('按成功、失败和超时计算，不含取消'),
    },
  ]
})

async function loadStatistics() {
  loading.value = true
  error.value = null
  try {
    summary.value = await dashboardApi.summary(recentRange.value)
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

const refreshSecs = useAutoRefresh('dashboard', load, () => !loading.value)
</script>

<style scoped>
.recent-range-select {
  flex: 0 1 160px;
  min-width: 145px;
}

.dashboard-controls {
  flex-wrap: nowrap;
}

.dashboard-controls :deep(.refresh-select) {
  flex: 1 1 160px;
  min-width: 125px;
}

.dashboard-controls :deep(.recent-range-select) {
  flex: 1 1 160px;
  min-width: 125px;
}

.dashboard-refresh-btn {
  flex: 0 0 auto;
}

.execution-stat-grid {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 16px;
}

.execution-stat {
  min-width: 0;
  padding: 4px 0;
}

.execution-stat-value {
  font-size: 1.5rem;
  font-weight: 700;
  line-height: 1.2;
}

.slow-task-list {
  display: grid;
  gap: 8px;
}

.slow-task-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 0;
}

@media (max-width: 600px) {
  .recent-range-select {
    min-width: 0;
  }

  .dashboard-controls :deep(.refresh-select),
  .dashboard-controls :deep(.recent-range-select) {
    min-width: 0;
  }

  .execution-stat-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
</style>
