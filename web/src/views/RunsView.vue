<template>
  <div class="page-header">
    <div>
      <div class="page-title">执行记录</div>
      <div class="page-subtitle">所有任务的运行历史，点击行查看输出详情</div>
    </div>
    <v-btn variant="tonal" prepend-icon="mdi-refresh" :loading="loading" @click="load">
      刷新
    </v-btn>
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

  <v-card class="surface-card mb-5">
    <v-card-text class="d-flex flex-wrap ga-3 align-center">
      <v-select
        v-model="filterJob"
        :items="jobOptions"
        item-title="title"
        item-value="value"
        label="任务"
        density="compact"
        variant="outlined"
        hide-details
        style="max-width: 280px; min-width: 200px"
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
        style="max-width: 200px; min-width: 160px"
      />
    </v-card-text>
  </v-card>

  <v-card class="surface-card">
    <v-table density="comfortable" hover>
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
      <tbody>
        <tr
          v-for="run in runs"
          :key="run.id"
          class="hover-row"
          @click="openRun(run)"
        >
          <td>
            <router-link
              :to="`/jobs/${run.jobId}`"
              class="text-decoration-none font-weight-medium"
            >
              {{ run.jobName ?? run.jobId }}
            </router-link>
            <div class="text-caption text-medium-emphasis mono">{{ run.id.slice(0, 8) }}</div>
          </td>
          <td><StatusChip :status="run.status" /></td>
          <td class="text-medium-emphasis">{{ triggerLabel(run.trigger) }}</td>
          <td class="mono text-caption text-medium-emphasis">
            {{ run.agentId?.slice(0, 8) ?? '—' }}
          </td>
          <td class="text-medium-emphasis">{{ formatDateTime(run.startedAt) }}</td>
          <td class="text-medium-emphasis">{{ formatDuration(run.durationMs) }}</td>
          <td class="mono text-medium-emphasis">{{ run.exitCode ?? '—' }}</td>
        </tr>
        <tr v-if="!loading && runs.length === 0">
          <td colspan="7">
            <div class="empty-hint">没有符合条件的执行记录。</div>
          </td>
        </tr>
      </tbody>
    </v-table>

    <v-card-actions class="px-5 pb-4">
      <span class="text-caption text-medium-emphasis">
        第 {{ page }} / {{ pages }} 页 · 共 {{ total }} 条
      </span>
      <v-spacer />
      <v-btn
        icon="mdi-chevron-left"
        variant="text"
        size="small"
        :disabled="offset === 0"
        @click="goPage(-1)"
      />
      <v-btn
        icon="mdi-chevron-right"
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

import { jobsApi, runsApi } from '@/api'
import RunDetailDialog from '@/components/RunDetailDialog.vue'
import StatusChip from '@/components/StatusChip.vue'
import type { JobRun, JobView, RunStatus } from '@/types'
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

const jobs = ref<JobView[]>([])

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
  ...jobs.value.map((job) => ({ title: job.name, value: job.id })),
])

async function load() {
  loading.value = true
  error.value = null
  try {
    const result = await runsApi.list({
      jobId: filterJob.value || undefined,
      status: filterStatus.value as RunStatus | '',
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

watch([filterJob, filterStatus], () => {
  offset.value = 0
  void load()
})

onMounted(() => {
  void loadJobs()
  void load()
})
</script>