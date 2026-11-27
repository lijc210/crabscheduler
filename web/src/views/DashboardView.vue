<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">调度总览</h1>
      <div class="page-subtitle">任务、节点与近期执行情况</div>
    </div>
    <div class="d-flex align-center flex-wrap ga-2">
      <RefreshIntervalSelect v-model="refreshSecs" />
      <v-btn variant="outlined" prepend-icon="mdi-refresh" :loading="loading" @click="load">
        刷新
      </v-btn>
      <v-btn color="primary" prepend-icon="mdi-calendar-clock" to="/jobs">
        管理任务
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
  >
    当前没有在线执行节点，定时任务会停留在队列中。
    <template #append>
      <v-btn variant="text" size="small" to="/agents">查看节点</v-btn>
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

  <v-row class="mt-1">
    <v-col cols="12" lg="8">
      <v-card class="surface-card h-100">
        <v-card-title class="d-flex align-center px-5 pt-5">
          <span class="section-title">最近运行</span>
          <v-spacer />
          <v-btn variant="text" size="small" to="/runs" append-icon="mdi-arrow-right">
            全部记录
          </v-btn>
        </v-card-title>

        <ResponsiveTable label="最近运行">
          <thead>
            <tr>
              <th class="text-left">任务</th>
              <th class="text-left">状态</th>
              <th class="text-left">触发</th>
              <th class="text-left">耗时</th>
              <th class="text-left">入队时间</th>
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
              <td role="cell" data-label="状态"><StatusChip :status="run.status" /></td>
              <td role="cell" data-label="触发" class="text-medium-emphasis">{{ triggerLabel(run.trigger) }}</td>
              <td role="cell" data-label="耗时" class="text-medium-emphasis">{{ formatDuration(run.durationMs) }}</td>
              <td role="cell" data-label="入队时间" class="text-medium-emphasis">
                <div>
                  {{ formatRelative(run.queuedAt) }}
                  <v-btn class="mobile-run-action" size="small" variant="text" prepend-icon="mdi-text-box-outline"
                    @click.stop="openRun(run)">查看输出</v-btn>
                </div>
              </td>
            </tr>
            <tr v-if="!loading && recentRuns.length === 0" role="row">
              <td colspan="5" role="cell">
                <div class="empty-hint">
                  还没有执行记录。创建任务后，手动触发或等待调度器分发。
                </div>
              </td>
            </tr>
          </tbody>
        </ResponsiveTable>
      </v-card>
    </v-col>

    <v-col cols="12" lg="4">
      <v-card class="surface-card h-100">
        <v-card-title class="px-5 pt-5">
          <span class="section-title">调度快照</span>
        </v-card-title>
        <v-card-text class="px-5">
          <div class="d-flex justify-space-between align-center mb-3">
            <div class="text-medium-emphasis text-body-2">排队中</div>
            <div class="font-weight-bold">{{ summary?.queuedRuns ?? 0 }}</div>
          </div>
          <div class="d-flex justify-space-between align-center mb-4">
            <div class="text-medium-emphasis text-body-2">运行中</div>
            <div class="font-weight-bold">{{ summary?.runningRuns ?? 0 }}</div>
          </div>

          <v-divider class="mb-4" />

          <div class="d-flex justify-space-between align-center mb-2">
            <div class="text-medium-emphasis text-body-2">今日成功率</div>
            <div class="font-weight-bold">
              {{ (summary?.successRate ?? 0).toFixed(1) }}%
            </div>
          </div>
          <v-progress-linear
            :model-value="summary?.successRate ?? 0"
            color="success"
            height="8"
            rounded
            class="mb-4"
          />

          <div class="d-flex justify-space-between text-caption">
            <span class="text-success">
              成功 {{ summary?.runsSucceededToday ?? 0 }}
            </span>
            <span class="text-error">
              失败 {{ summary?.runsFailedToday ?? 0 }}
            </span>
          </div>

          <v-divider class="my-4" />

          <div class="d-flex justify-space-between align-center">
            <div class="text-medium-emphasis text-body-2">在线节点</div>
            <div class="font-weight-bold">
              {{ summary?.agentsOnline ?? 0 }} / {{ summary?.agentsTotal ?? 0 }}
            </div>
          </div>
          <div class="d-flex justify-space-between align-center mt-3">
            <div class="text-medium-emphasis text-body-2">已启用任务</div>
            <div class="font-weight-bold">
              {{ summary?.jobsEnabled ?? 0 }} / {{ summary?.jobsTotal ?? 0 }}
            </div>
          </div>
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

const summary = ref<DashboardSummary | null>(null)
const recentRuns = ref<JobRun[]>([])
const loading = ref(false)
const error = ref<string | null>(null)

const selectedRun = ref<JobRun | null>(null)
const runDialogOpen = ref(false)

async function load() {
  loading.value = true
  error.value = null
  try {
    const [summaryData, runsPage] = await Promise.all([
      dashboardApi.summary(),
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
      label: '任务总数',
      value: data?.jobsTotal ?? 0,
      hint: `${data?.jobsEnabled ?? 0} 个已启用`,
      icon: 'mdi-calendar-clock',
      color: 'primary',
    },
    {
      label: '在线节点',
      value: data?.agentsOnline ?? 0,
      hint: `共 ${data?.agentsTotal ?? 0} 个节点`,
      icon: 'mdi-server-network',
      color: 'success',
    },
    {
      label: '今日运行',
      value: data?.runsToday ?? 0,
      hint: `失败 ${data?.runsFailedToday ?? 0} 次`,
      icon: 'mdi-history',
      color: 'info',
    },
    {
      label: '成功率',
      value: `${(data?.successRate ?? 0).toFixed(1)}%`,
      hint: '基于今日已完成的运行',
      icon: 'mdi-check-decagram',
      color: 'warning',
    },
  ]
})

const refreshSecs = useAutoRefresh('dashboard', load, () => !loading.value)
</script>
