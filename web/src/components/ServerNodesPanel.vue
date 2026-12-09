<template>
  <div>
    <div class="panel-toolbar">
      <div class="panel-intro text-body-2 text-medium-emphasis">{{ $t('控制平面进程本身。当前没有多实例集群，一个部署只对应一条记录；反向代理或多副本部署时请以监听地址区分实例。') }}</div>
      <div class="panel-actions">
        <v-btn variant="outlined" prepend-icon="mdi-refresh" :loading="loading" @click="load(false)">{{ $t('刷新') }}</v-btn>
      </div>
    </div>

    <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">
      {{ error }} <v-btn variant="text" @click="load(false)">{{ $t('重试') }}</v-btn>
    </v-alert>

    <v-skeleton-loader v-if="!node && loading" type="table-row" class="surface-card" />

    <ResponsiveTable v-else-if="node" class="surface-card" :label="$t('服务端节点')" density="compact">
      <thead>
        <tr>
          <th scope="col">{{ $t('节点') }}</th>
          <th scope="col">{{ $t('状态') }}</th>
          <th scope="col">{{ $t('启动时间') }}</th>
          <th scope="col">{{ $t('已运行') }}</th>
          <th scope="col">{{ $t('服务端版本') }}</th>
          <th scope="col">{{ $t('工作空间') }}</th>
          <th scope="col">{{ $t('执行节点') }}</th>
          <th scope="col">{{ $t('执行中') }}</th>
          <th scope="col">{{ $t('日志') }}</th>
        </tr>
      </thead>
      <tbody role="rowgroup">
        <tr role="row">
          <td role="cell">
            <span class="font-weight-medium text-truncate">{{ node.name }}</span>
            <div class="text-caption text-medium-emphasis mono">{{ node.bind }}</div>
          </td>
          <td role="cell" :data-label="$t('状态')">
            <v-chip color="success" prepend-icon="mdi-check-circle-outline" size="x-small" variant="tonal" label>{{ $t('运行中') }}</v-chip>
          </td>
          <td role="cell" :data-label="$t('启动时间')">{{ formatDateTime(node.startedAt) }}</td>
          <td role="cell" :data-label="$t('已运行')">{{ uptimeText(node.startedAt) }}</td>
          <td role="cell" :data-label="$t('服务端版本')"><span class="mono">v{{ node.version }}</span></td>
          <td role="cell" :data-label="$t('工作空间')">{{ node.workspaceCount }} {{ $t('个') }}</td>
          <td role="cell" :data-label="$t('执行节点')">
            <span>{{ node.onlineAgents }} / {{ node.totalAgents }}</span>
            <span class="text-caption text-medium-emphasis">{{ $t('（在线 / 总数）') }}</span>
          </td>
          <td role="cell" :data-label="$t('执行中')">
            <div class="d-flex align-center flex-wrap ga-1">
              <v-chip :color="node.runningRuns > 0 ? 'info' : 'grey'" size="x-small" variant="tonal" label>
                {{ node.runningRuns }} {{ $t('执行中') }}
              </v-chip>
              <v-chip v-if="node.queuedRuns > 0" color="warning" size="x-small" variant="tonal" label>
                {{ node.queuedRuns }} {{ $t('排队') }}
              </v-chip>
            </div>
          </td>
          <td role="cell" :data-label="$t('日志')">
            <v-btn icon="mdi-console-line" variant="text" size="x-small"
              :aria-label="$t('查看服务端节点') + ' ' + node.name + $t(' 的日志')" :title="$t('查看服务端日志')" @click="logsOpen = true" />
          </td>
        </tr>
      </tbody>
    </ResponsiveTable>

    <p class="text-caption text-medium-emphasis mt-3 mb-0">{{ $t('「查看日志」显示该进程自身的运行日志（最近 2000 行，仅存于内存），点击「日志」列的图标即可打开。数据每 30 秒刷新一次。') }}</p>

    <ServerLogsDialog v-model="logsOpen" :node="node" />
  </div>
</template>

<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'

import { serverApi } from '@/api'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import ServerLogsDialog from '@/components/ServerLogsDialog.vue'
import type { ServerNodeOverview } from '@/types'
import { formatDateTime } from '@/utils/format'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const node = ref<ServerNodeOverview | null>(null)
const loading = ref(true)
const error = ref('')
const logsOpen = ref(false)
const now = ref(Date.now())

let timer: number | undefined

async function load(silent: boolean) {
  if (!silent) loading.value = true
  try {
    node.value = await serverApi.node()
    error.value = ''
  } catch (err) {
    error.value = err instanceof Error ? err.message : t('读取服务端节点失败')
  } finally {
    loading.value = false
    now.value = Date.now()
  }
}

/** Uptime from the start timestamp so it keeps moving between refreshes. */
function uptimeText(startedAt: string): string {
  const seconds = Math.max(0, Math.floor((now.value - new Date(startedAt).getTime()) / 1000))
  if (!Number.isFinite(seconds)) return '—'
  const days = Math.floor(seconds / 86_400)
  const hours = Math.floor((seconds % 86_400) / 3_600)
  const minutes = Math.floor((seconds % 3_600) / 60)
  if (days) return `${days} ${t('天')} ${hours} ${t('小时')}`
  if (hours) return `${hours} ${t('小时')} ${minutes} ${t('分')}`
  if (minutes) return `${minutes} ${t('分')}`
  return `${seconds} ${t('秒')}`
}

onMounted(() => {
  void load(false)
  timer = window.setInterval(() => {
    if (!document.hidden) void load(true)
  }, 30_000)
})

onUnmounted(() => window.clearInterval(timer))
</script>

<style scoped>
.panel-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
  margin-bottom: 12px;
}

.panel-intro {
  flex: 1 1 22rem;
  min-width: 0;
}

/* Stay on the right even when the intro wraps onto its own line. */
.panel-actions {
  display: flex;
  flex-shrink: 0;
  gap: 8px;
  margin-left: auto;
}
</style>
