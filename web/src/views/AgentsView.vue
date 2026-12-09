<template>
  <div class="page-header">
    <div class="d-flex align-center flex-wrap ga-2">
      <h1 class="page-title">{{ $t('执行节点') }}</h1>
      <v-btn variant="text" size="small" :append-icon="showPolicy ? 'mdi-chevron-up' : 'mdi-chevron-down'"
        :aria-expanded="showPolicy" aria-controls="agent-policy" @click="showPolicy = !showPolicy">{{ $t('同步与心跳说明') }}</v-btn>
    </div>
    <div class="d-flex align-center flex-wrap ga-2">
      <RefreshIntervalSelect v-model="refreshSecs" />
      <v-btn variant="outlined" prepend-icon="mdi-refresh" :loading="loading" :disabled="retiring || updating"
        @click="reload">{{ $t('刷新') }}</v-btn>
      <v-btn variant="outlined" :prepend-icon="listView ? 'mdi-view-grid-outline' : 'mdi-view-list-outline'"
        @click="listView = !listView">
        {{ listView ? $t('卡片视图') : $t('列表视图') }}
      </v-btn>
    </div>
    <div v-show="showPolicy" id="agent-policy" class="w-100">
      <div class="page-subtitle">{{ $t('脚本发布后，节点下次联系服务端时自动拉取。「本地脚本版本」旁的状态表示节点是否已同步当前发布版本。') }}</div>
      <div class="page-subtitle">{{ $t('预计下次上报按最近心跳和上报间隔估算。到点后页面会短时间加快刷新，等待节点确认版本就绪。') }}</div>
      <div class="page-subtitle">{{ $t('停止接收新任务不影响节点心跳，已领取的任务仍会执行并回传结果。') }}</div>
      <div class="page-subtitle">{{ $t('节点退役时，先在部署端停止 Agent，等节点显示离线后再到「更多操作」清理记录。') }}</div>
      <div class="page-subtitle">{{ $t('「查看日志」显示节点自身运行日志，仅在打开面板期间推送（约 1 秒一次），关闭后自动停止；仅保留最近 500 行，服务端重启后清空。') }}</div>
      <template v-if="heartbeatPolicy">
        <div class="page-subtitle">
          {{ $t('Agent 上报间隔：') }} {{ heartbeatPolicy.pollIntervalSecs }} {{ $t('秒（服务端统一配置）') }}
        </div>
        <div class="page-subtitle">
          {{ $t('离线检测：每') }} {{ heartbeatPolicy.checkIntervalSecs }} {{ $t('秒检查一次，超过') }} {{ heartbeatPolicy.offlineAfterSecs }} {{ $t('秒未联系即判为离线（所有节点）') }}
        </div>
      </template>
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

  <v-card v-if="agents.length > 0 || filtersActive" class="surface-card mb-5">
    <v-card-text>
      <div class="d-flex flex-wrap align-center ga-3">
        <v-text-field v-model="keyword" :label="$t('搜索节点')" :placeholder="$t('名称、主机名或标签')" prepend-inner-icon="mdi-magnify"
          density="compact" variant="outlined" clearable hide-details class="node-filter node-search" />
        <v-autocomplete v-model="filterLabel" :items="labelOptions" :label="$t('标签')" :placeholder="$t('全部标签')" return-object
          density="compact" variant="outlined" clearable hide-details class="node-filter" />
        <v-select v-model="filterStatus" :items="statusOptions" :label="$t('在线状态')"
          density="compact" variant="outlined" hide-details class="node-filter" />
        <v-select v-model="filterAccepts" :items="acceptsOptions" :label="$t('接收任务')"
          density="compact" variant="outlined" hide-details class="node-filter" />
        <v-select v-model="filterRunning" :items="runningOptions" :label="$t('执行情况')"
          density="compact" variant="outlined" hide-details class="node-filter" />
        <v-select v-model="filterRelease" :items="releaseOptions" :label="$t('脚本同步')"
          density="compact" variant="outlined" hide-details class="node-filter" />
      </div>
      <div class="d-flex align-center flex-wrap ga-2 mt-3">
        <span class="text-body-2 text-medium-emphasis" role="status">显示 {{ filteredAgents.length }} / {{ agents.length }} 个节点</span>
        <v-btn v-if="filtersActive" variant="text" size="small" @click="resetFilters">{{ $t('清除筛选') }}</v-btn>
      </div>
    </v-card-text>
  </v-card>

  <ResponsiveTable v-if="filteredAgents.length > 0 && listView" density="compact" class="surface-card agent-table"
    :label="$t('执行节点列表')">
    <thead>
      <tr>
        <th scope="col">{{ $t('节点') }}</th>
        <th scope="col">{{ $t('状态') }}</th>
        <th scope="col">{{ $t('已安装版本') }}</th>
        <th scope="col">{{ $t('版本发布时间') }}</th>
        <th scope="col">{{ $t('最近心跳') }}</th>
        <th scope="col">{{ $t('存活时间') }}</th>
        <th scope="col">{{ $t('并发容量') }}</th>
        <th scope="col">{{ $t('执行中') }}</th>
        <th scope="col">{{ $t('Agent 版本') }}</th>
        <th scope="col">{{ $t('标签') }}</th>
        <th scope="col">{{ $t('日志') }}</th>
        <th v-if="isAdmin" scope="col">{{ $t('操作') }}</th>
      </tr>
    </thead>
    <tbody role="rowgroup">
      <tr v-for="agent in filteredAgents" :key="agent.id" role="row">
        <td role="cell">{{ agent.name }}</td>
        <td role="cell" :data-label="$t('状态')">
          <div class="d-flex align-center flex-wrap ga-1">
            <v-chip :color="agent.status === 'online' ? 'success' : 'error'"
              :prepend-icon="agent.status === 'online' ? 'mdi-check-circle-outline' : 'mdi-close-circle-outline'"
              size="x-small" variant="tonal" label>
              {{ agent.status === 'online' ? '在线' : '离线' }}
            </v-chip>
            <v-chip :color="agent.acceptsTasks ? 'info' : 'warning'"
              :prepend-icon="agent.acceptsTasks ? 'mdi-play-circle-outline' : 'mdi-pause-circle-outline'"
              size="x-small" variant="tonal" label
              :title="'管理员设置的节点接收任务开关'">
              {{ agent.acceptsTasks ? '接收任务' : '停止接收' }}
            </v-chip>
          </div>
        </td>
        <td role="cell" :data-label="$t('已安装版本')">
          <div class="d-flex align-center flex-wrap ga-2">
            <code v-if="agent.localScriptRelease" :title="agent.localScriptRelease.versionId">{{ agent.localScriptRelease.versionId.slice(0, 12) }}</code>
            <span v-else class="text-medium-emphasis">—</span>
            <v-chip v-if="agent.scriptRelease" :color="agent.status === 'offline' ? 'grey' : releaseState(agent.scriptRelease.status).color"
              :title="releaseHint(agent)" size="x-small" variant="tonal" label>
              {{ releaseState(agent.scriptRelease.status).label }}
            </v-chip>
          </div>
          <div v-if="nextReports.has(agent.id)" class="text-caption text-medium-emphasis">
            {{ nextReports.get(agent.id) }}
          </div>
          <div v-if="releaseReport(agent)" class="text-caption"
            :class="releaseReport(agent)?.stale ? 'text-warning' : 'text-medium-emphasis'"
            :title="releaseReport(agent)?.hint">
            <v-icon v-if="releaseReport(agent)?.stale" icon="mdi-alert-outline" size="x-small" class="mr-1" />
            {{ releaseReport(agent)?.text }}<template v-if="releaseReport(agent)?.stale">{{ $t('（状态可能已过期）') }}</template>
          </div>
          <div v-if="agent.scriptRelease?.status === 'unsupported'" class="text-caption text-warning release-summary"
            :title="unsupportedReleaseHint(agent)">{{ $t('未启用版本同步：Agent 未上报版本状态（常见原因：明文 HTTP 主机未授信或 Agent 版本过旧）') }}</div>
          <div v-if="agent.localScriptRelease" class="text-caption release-summary">
            {{ agent.localScriptRelease.summary || '—' }}
          </div>
        </td>
        <td role="cell" :data-label="$t('版本发布时间')">
          {{ agent.localScriptRelease ? formatDateTime(agent.localScriptRelease.publishedAt) : '—' }}
        </td>
        <td role="cell" :data-label="$t('最近心跳')" :title="formatDateTime(agent.lastHeartbeatAt)">{{ formatRelative(agent.lastHeartbeatAt) }}</td>
        <td role="cell" :data-label="$t('存活时间')" :title="agent.status === 'online' ? `上线于 ${formatDateTime(agent.onlineSince)}` : '节点离线'">
          {{ agentUptime(agent) }}
        </td>
        <td role="cell" :data-label="$t('并发容量')">{{ agent.capacityOverride ?? agent.capacity }}</td>
        <td role="cell" :data-label="$t('执行中')">
          <router-link :to="{ name: 'runs', query: { agentId: agent.id, status: 'running' } }"
            :aria-label="`查看 ${agent.name} 的 ${agent.runningCount} 条运行中记录`">{{ agent.runningCount }}</router-link>
        </td>
        <td role="cell" :data-label="$t('Agent 版本')">
          <span class="mono">{{ agent.version }}</span>
          <v-chip v-if="agent.protocolOutdated" color="warning" size="x-small" variant="tonal" label class="ml-2"
            :title="$t('该节点的 Agent 协议版本低于服务端要求，请升级 Agent 二进制')">{{ $t('版本过旧') }}</v-chip>
        </td>
        <td role="cell" :data-label="$t('标签')">
          <div v-if="displayAgentLabels(agent).length" class="d-flex flex-wrap justify-end ga-1">
            <v-chip v-for="label in displayAgentLabels(agent)" :key="label" size="x-small" variant="tonal">
              {{ label }}
            </v-chip>
          </div>
          <span v-else class="text-medium-emphasis">{{ $t('无') }}</span>
        </td>
        <td role="cell" :data-label="$t('日志')">
          <v-btn icon="mdi-console-line" variant="text" size="x-small"
            :aria-label="`查看 ${agent.name} 的实时日志`" :title="$t('查看实时日志')" @click="openLogs(agent)" />
        </td>
        <td v-if="isAdmin" role="cell" :data-label="$t('操作')">
          <AgentActionsMenu :agent="agent" @capacity="openCapacity(agent)" @toggle="toggleTarget = agent" @retire="openRetire(agent)" />
        </td>
      </tr>
    </tbody>
  </ResponsiveTable>

  <v-row v-else-if="filteredAgents.length > 0">
    <v-col v-for="agent in filteredAgents" :key="agent.id" cols="12" md="6" xl="4">
      <v-card class="surface-card h-100">
        <v-card-text class="pa-5">
          <div class="d-flex align-start ga-3">
            <v-avatar size="42" color="primary" variant="tonal">
              <v-icon icon="mdi-server" />
            </v-avatar>
            <div class="flex-grow-1 break-anywhere">
              <div class="d-flex align-center ga-2 flex-wrap">
                <span class="font-weight-medium">{{ agent.name }}</span>
                <v-chip
                  :color="agent.status === 'online' ? 'success' : 'error'"
                  :prepend-icon="agent.status === 'online' ? 'mdi-check-circle-outline' : 'mdi-close-circle-outline'"
                  size="x-small"
                  variant="tonal"
                  label
                >
                  {{ agent.status === 'online' ? '在线' : '离线' }}
                </v-chip>
                <v-chip :color="agent.acceptsTasks ? 'info' : 'warning'"
                  :prepend-icon="agent.acceptsTasks ? 'mdi-play-circle-outline' : 'mdi-pause-circle-outline'"
                  size="x-small" variant="tonal" label
                  :title="'管理员设置的节点接收任务开关'">
                  {{ agent.acceptsTasks ? '接收任务' : '停止接收' }}
                </v-chip>
              </div>
            </div>
            <v-btn icon="mdi-console-line" variant="text" size="small"
              :aria-label="`查看 ${agent.name} 的实时日志`" :title="$t('查看实时日志')" @click="openLogs(agent)" />
            <AgentActionsMenu v-if="isAdmin" :agent="agent" @capacity="openCapacity(agent)" @toggle="toggleTarget = agent" @retire="openRetire(agent)" />
          </div>

          <v-divider class="my-4" />

          <div class="agent-row">
            <span class="agent-label" :title="$t('节点最近一次报告已安装并校验的脚本版本')">{{ $t('已安装版本') }}</span>
            <div>
              <div class="d-flex flex-wrap ga-2 align-center justify-end">
                <code v-if="agent.localScriptRelease" :title="agent.localScriptRelease.versionId">{{ agent.localScriptRelease.versionId.slice(0, 12) }}</code>
                <span v-else class="text-medium-emphasis">—</span>
                <v-chip v-if="agent.scriptRelease" :color="agent.status === 'offline' ? 'grey' : releaseState(agent.scriptRelease.status).color"
                  :title="releaseHint(agent)" size="x-small" variant="tonal" label>
                  {{ releaseState(agent.scriptRelease.status).label }}
                </v-chip>
              </div>
              <div v-if="nextReports.has(agent.id)" class="text-caption text-medium-emphasis">
                {{ nextReports.get(agent.id) }}
              </div>
              <div v-if="releaseReport(agent)" class="text-caption text-end"
                :class="releaseReport(agent)?.stale ? 'text-warning' : 'text-medium-emphasis'"
                :title="releaseReport(agent)?.hint">
                {{ releaseReport(agent)?.text }}<template v-if="releaseReport(agent)?.stale">{{ $t('（状态可能已过期）') }}</template>
              </div>
              <div v-if="agent.scriptRelease?.status === 'unsupported'" class="text-caption text-warning text-end release-summary"
                :title="unsupportedReleaseHint(agent)">{{ $t('未启用版本同步：Agent 未上报版本状态（常见原因：明文 HTTP 主机未授信或 Agent 版本过旧）') }}</div>
            </div>
          </div>
          <template v-if="agent.localScriptRelease">
            <div class="agent-row">
              <span class="agent-label">{{ $t('版本发布时间') }}</span>
              <span>{{ formatDateTime(agent.localScriptRelease.publishedAt) }}</span>
            </div>
            <div class="agent-row align-start">
              <span class="agent-label">{{ $t('版本描述') }}</span>
              <span class="text-end release-summary">{{ agent.localScriptRelease.summary || '—' }}</span>
            </div>
          </template>
          <div class="agent-row">
            <span class="agent-label">{{ $t('并发容量') }}</span>
            <span>{{ agent.capacityOverride ?? agent.capacity }}</span>
          </div>
          <div class="agent-row">
            <span class="agent-label">{{ $t('执行中') }}</span>
            <router-link :to="{ name: 'runs', query: { agentId: agent.id, status: 'running' } }"
              :aria-label="`查看 ${agent.name} 的 ${agent.runningCount} 条运行中记录`">{{ agent.runningCount }}</router-link>
          </div>
          <div class="agent-row">
            <span class="agent-label">{{ $t('Agent 版本') }}</span>
            <span>
              <span class="mono">{{ agent.version }}</span>
              <v-chip v-if="agent.protocolOutdated" color="warning" size="x-small" variant="tonal" label class="ml-2"
                :title="$t('该节点的 Agent 协议版本低于服务端要求，请升级 Agent 二进制')">{{ $t('版本过旧') }}</v-chip>
            </span>
          </div>
          <div class="agent-row">
            <span class="agent-label">{{ $t('最近心跳') }}</span>
            <span :title="formatDateTime(agent.lastHeartbeatAt)">
              {{ formatRelative(agent.lastHeartbeatAt) }}
            </span>
          </div>
          <div class="agent-row">
            <span class="agent-label">{{ $t('存活时间') }}</span>
            <span :title="agent.status === 'online' ? `上线于 ${formatDateTime(agent.onlineSince)}` : '节点离线'">
              {{ agentUptime(agent) }}
            </span>
          </div>
          <div class="agent-row align-start">
            <span class="agent-label">{{ $t('标签') }}</span>
            <div v-if="displayAgentLabels(agent).length" class="d-flex flex-wrap justify-end ga-1">
              <v-chip v-for="label in displayAgentLabels(agent)" :key="label" size="x-small" variant="tonal">
                {{ label }}
              </v-chip>
            </div>
            <span v-else class="text-medium-emphasis">{{ $t('无') }}</span>
          </div>
        </v-card-text>
      </v-card>
    </v-col>
  </v-row>

  <v-card v-else-if="agents.length > 0" class="surface-card">
    <div class="empty-hint">
      <div class="text-subtitle-1 font-weight-medium">{{ $t('没有符合筛选条件的节点') }}</div>
    </div>
  </v-card>

  <v-card v-else-if="!loading && !error" class="surface-card">
    <div class="empty-hint">
      <v-icon icon="mdi-server-plus" size="44" class="mb-3" />
      <div class="text-subtitle-1 font-weight-medium mb-2">{{ $t('还没有执行节点') }}</div>
      <p class="mb-4">{{ $t('在任意机器上启动 Agent 并指向控制中心：') }}</p>
      <pre class="code-block text-left mono">cargo run -p cs-agent -- \
  --server-url http://127.0.0.1:8080 \
  --token dev-agent-token-change-me \
  --labels '["env=dev"]'</pre>
      <p class="mt-4 text-caption">{{ $t('Agent 会自动注册并持续轮询队列；节点标签用于匹配任务的标签要求。') }}</p>
    </div>
  </v-card>

  <v-dialog v-model="capacityOpen" max-width="480" :persistent="updating" aria-labelledby="agent-capacity-title">
    <v-card v-if="capacityTarget">
      <v-card-title id="agent-capacity-title">{{ $t('修改并发容量') }}</v-card-title>
      <v-form @submit.prevent="saveCapacity">
        <v-card-text class="break-anywhere">
          <p class="mb-3"><strong>{{ capacityTarget.name }}</strong>{{ $t('的并发容量由其所有工作空间共享。调低容量不会中断已运行的任务。') }}</p>
          <v-text-field v-model="capacityDraft" :label="$t('并发容量')" type="number" min="1" :max="maxCapacity" step="1"
            :placeholder="String(capacityTarget.capacity)" clearable persistent-hint
            :hint="`留空则使用 Agent 启动配置（${capacityTarget.capacity}）`" :disabled="updating" />
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" :disabled="updating" @click="capacityTarget = null">{{ $t('取消') }}</v-btn>
          <v-btn type="submit" color="primary" variant="flat" :loading="updating" :disabled="loading || !capacityValid">{{ $t('保存') }}</v-btn>
        </v-card-actions>
      </v-form>
    </v-card>
  </v-dialog>

  <v-dialog v-model="toggleOpen" max-width="440" :persistent="updating">
    <v-card v-if="toggleTarget">
      <v-card-title class="pt-5 px-6">{{ agentAction(toggleTarget) }}</v-card-title>
      <v-card-text class="px-6 break-anywhere">
        <p>{{ $t('确认对') }}<strong>{{ toggleTarget.name }}</strong> {{ agentAction(toggleTarget) }}？</p>
        <p v-if="toggleTarget.acceptsTasks" class="mt-2">{{ $t('已领取的任务会继续执行并回传结果，节点心跳不受影响。仅绑定此节点的待执行任务会继续排队。') }}</p>
        <p v-else class="mt-2">{{ $t('节点在线后即可继续领取新任务。') }}</p>
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="updating" @click="toggleTarget = null">{{ $t('取消') }}</v-btn>
        <v-btn :color="toggleTarget.acceptsTasks ? 'warning' : 'primary'" :loading="updating"
          :disabled="loading" @click="confirmToggle">{{ $t('确认') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="retireOpen" max-width="440" :persistent="retiring">
    <v-card>
      <v-card-title class="pt-5 px-6">{{ $t('清理退役节点') }}</v-card-title>
      <v-card-text class="px-6 break-anywhere">
        <p>{{ $t('确认') }}<strong>{{ retireTarget?.name }}</strong>{{ $t('已在部署端停止且不会重新上线？') }}</p>
        <p class="mt-2">{{ $t('此操作只清理当前工作空间的注册记录，保留历史执行和日志，不会停止 Agent。') }}</p>
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="retiring" @click="retireTarget = null">{{ $t('取消') }}</v-btn>
        <v-btn color="error" :loading="retiring" :disabled="loading" @click="confirmRetire">{{ $t('清理记录') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <AgentLogsDialog v-model="logsOpen" :agent="logTarget" />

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
import { computed, reactive, ref, watch } from 'vue'

import { agentsApi } from '@/api'
import { isAdmin } from '@/api/auth'
import AgentActionsMenu from '@/components/AgentActionsMenu.vue'
import AgentLogsDialog from '@/components/AgentLogsDialog.vue'
import RefreshIntervalSelect from '@/components/RefreshIntervalSelect.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import { usePagePreference } from '@/composables/usePagePreference'
import type { Agent, AgentHeartbeatPolicy, AgentOverview, AgentReleaseStatus, AgentStatus } from '@/types'
import { formatDateTime, formatRelative } from '@/utils/format'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const agents = ref<AgentOverview[]>([])
const keyword = ref<string | null>('')
const filterLabel = ref<{ title: string; value: string } | null>(null)
const filterStatus = ref<AgentStatus | ''>('')
const filterAccepts = ref<'accepting' | 'paused' | ''>('')
const filterRunning = ref<'running' | 'idle' | ''>('')
const filterRelease = ref<AgentReleaseStatus | 'unpublished' | ''>('')
const statusOptions = computed(() => [
  { title: t('全部'), value: '' },
  { title: t('在线'), value: 'online' },
  { title: t('离线'), value: 'offline' },
])
const acceptsOptions = computed(() => [
  { title: t('全部'), value: '' },
  { title: t('接收任务'), value: 'accepting' },
  { title: t('停止接收'), value: 'paused' },
])
const runningOptions = computed(() => [
  { title: t('全部'), value: '' },
  { title: t('有任务执行中'), value: 'running' },
  { title: t('无任务执行中'), value: 'idle' },
])

function agentLabels(agent: Agent) {
  const labels = Object.entries(agent.labels).map(([key, value]) => {
    const label = `${key}=${value}`
    return { title: `${label}（任务匹配）`, value: `task:${JSON.stringify([key, value])}` }
  })
  if (agent.label.trim()) labels.unshift({ title: agent.label, value: `display:${agent.label}` })
  return labels
}

function displayAgentLabels(agent: Agent) {
  const labels = Object.entries(agent.labels).map(([key, value]) => `${key}=${value}`)
  if (agent.label.trim()) labels.unshift(agent.label)
  return labels
}

function agentUptime(agent: Agent): string {
  if (agent.status !== 'online') return t('离线')
  const startedAt = new Date(agent.onlineSince).getTime()
  if (Number.isNaN(startedAt)) return '—'

  const totalSeconds = Math.max(0, Math.floor((Date.now() - startedAt) / 1000))
  const days = Math.floor(totalSeconds / 86_400)
  const hours = Math.floor((totalSeconds % 86_400) / 3_600)
  const minutes = Math.floor((totalSeconds % 3_600) / 60)
  const seconds = totalSeconds % 60
  if (days) return `${days}天 ${hours}小时`
  if (hours) return `${hours}小时 ${minutes}分钟`
  if (minutes) return `${minutes}分钟 ${seconds}秒`
  return `${seconds}秒`
}

const labelOptions = computed(() => {
  const options = new Map<string, { title: string; value: string }>()
  for (const agent of agents.value) {
    for (const label of agentLabels(agent)) options.set(label.value, label)
  }
  return [
    { title: t('无标签'), value: 'none' },
    ...Array.from(options.values()).sort((left, right) => left.title.localeCompare(right.title, 'zh-CN')),
  ]
})
const normalizedKeyword = computed(() => keyword.value?.trim().toLowerCase() ?? '')
const filtersActive = computed(() => Boolean(normalizedKeyword.value || filterStatus.value
  || filterAccepts.value || filterRunning.value || filterRelease.value || filterLabel.value))
const filteredAgents = computed(() => agents.value.filter(agent => {
  if (filterStatus.value && agent.status !== filterStatus.value) return false
  if (filterAccepts.value && agent.acceptsTasks !== (filterAccepts.value === 'accepting')) return false
  if (filterRunning.value && (agent.runningCount > 0) !== (filterRunning.value === 'running')) return false
  if (filterRelease.value && (agent.scriptRelease?.status ?? 'unpublished') !== filterRelease.value) return false
  if (filterLabel.value) {
    const selected = filterLabel.value.value
    const labels = agentLabels(agent)
    if (selected === 'none' ? labels.length > 0 : !labels.some(label => label.value === selected)) return false
  }
  const query = normalizedKeyword.value
  if (!query) return true
  const labels = displayAgentLabels(agent)
  return [agent.name, agent.hostname, agent.label, ...labels].some(value => value.toLowerCase().includes(query))
}))

function resetFilters() {
  keyword.value = ''
  filterLabel.value = null
  filterStatus.value = ''
  filterAccepts.value = ''
  filterRunning.value = ''
  filterRelease.value = ''
}

const logsOpen = ref(false)
const logTarget = ref<AgentOverview | null>(null)

function openLogs(agent: AgentOverview) {
  logTarget.value = agent
  logsOpen.value = true
}

// Keep the open log dialog bound to the freshest snapshot of its node, so its
// status chip and hostname follow the periodic list refresh.
watch(agents, (list) => {
  const current = logTarget.value
  if (!current) return
  logTarget.value = list.find(agent => agent.id === current.id) ?? current
})

const heartbeatPolicy = ref<AgentHeartbeatPolicy | null>(null)
const loading = ref(false)
const error = ref<string | null>(null)
const listView = usePagePreference('agents', 'listView', false, [false, true])
const showPolicy = ref(false)
const confirmingRefreshMs = 5_000
const confirmingWindowMs = 60_000
const now = ref(Date.now())
let lastListRequestAt = 0

interface PendingReport {
  versionId: string
  lastReport: number
  checkAfter: number
}

const pendingReports = ref(new Map<string, PendingReport>())
watch([agents, heartbeatPolicy], () => {
  const next = new Map<string, PendingReport>()
  const interval = heartbeatPolicy.value?.pollIntervalSecs
  if (interval) {
    const checkedAt = Date.now()
    for (const agent of agents.value) {
      const release = agent.scriptRelease
      if (agent.status !== 'online' || release?.status !== 'not_ready') continue
      const lastReport = Date.parse(agent.lastHeartbeatAt)
      if (!Number.isFinite(lastReport)) continue
      const previous = pendingReports.value.get(agent.id)
      let checkAfter = lastReport + interval * 1000
      // Further heartbeats may arrive while the same version is still downloading.
      if (previous?.versionId === release.versionId) {
        checkAfter = previous.checkAfter
        if (lastReport > previous.lastReport) checkAfter = Math.min(checkAfter, checkedAt)
      }
      next.set(agent.id, { versionId: release.versionId, lastReport, checkAfter })
    }
  }
  pendingReports.value = next
})

const nextReports = computed(() => new Map(Array.from(pendingReports.value, ([id, report]) => {
  const seconds = Math.ceil((report.checkAfter - now.value) / 1000)
  return [id, seconds > 0 ? `预计 ${seconds} 秒后上报` : t('等待节点确认版本')]
})))

interface ReleaseReport {
  text: string
  stale: boolean
  hint: string
}

// Keep relative timestamps (heartbeat, version report) fresh even when no
// release confirmation is pending; the pending timer above only runs then.
watch(() => agents.value.length > 0, (hasAgents, _, onCleanup) => {
  if (!hasAgents) return
  const timer = window.setInterval(() => { now.value = Date.now() }, 5_000)
  onCleanup(() => window.clearInterval(timer))
})

// A node that stops reporting after an upgrade keeps its last known release
// state forever, so surface how old that snapshot is.
const staleReportAfterMs = computed(() => Math.max((heartbeatPolicy.value?.pollIntervalSecs ?? 5) * 3_000, 120_000))

const releaseReports = computed(() => {
  const reports = new Map<string, ReleaseReport>()
  for (const agent of agents.value) {
    // An agent that does not report versions has no release snapshot to age;
    // the unsupported hint explains why instead of showing a stale timestamp.
    if (agent.scriptRelease?.status === 'unsupported') continue
    const reportedAt = agent.scriptRelease?.reportedAt
    if (!reportedAt) continue
    const at = Date.parse(reportedAt)
    if (!Number.isFinite(at)) continue
    const stale = now.value - at > staleReportAfterMs.value
    reports.set(agent.id, {
      text: `版本状态上报于 ${formatRelative(reportedAt)}`,
      stale,
      hint: stale
        ? t('节点已长时间未上报版本状态，Agent 可能已停止工作或版本过旧')
        : t('节点最近一次上报脚本版本状态的时间'),
    })
  }
  return reports
})

function releaseReport(agent: AgentOverview) {
  return releaseReports.value.get(agent.id)
}

const releaseStates: Record<AgentReleaseStatus, { label: string; color: string; hint: string }> = {
  ready: { label: t('已就绪'), color: 'success', hint: t('节点已安装并校验当前发布版本') },
  not_ready: { label: t('待拉取'), color: 'grey', hint: t('节点尚未确认当前发布版本就绪') },
  failed: { label: t('拉取失败'), color: 'error', hint: t('节点最近一次安装或校验当前发布版本失败，将自动重试') },
  unsupported: {
    label: t('未启用版本同步'),
    color: 'warning',
    hint: t('节点未上报脚本版本状态，无法拉取已发布版本。请查看 Agent 启动日志'),
  },
}

function unsupportedReleaseHint(agent: AgentOverview) {
  if (agent.protocolOutdated) {
    return t('Agent 协议版本过旧，未上报脚本版本状态；请升级 Agent 二进制后重启节点')
  }
  return t('Agent 启动时禁用了脚本版本同步，常见原因是 server_url 使用明文 HTTP 且主机未列入 allow_plaintext_release_hosts；请检查 Agent 启动日志中的 script release sync is disabled 警告，必要时改为 HTTPS 或显式授信该主机并重启 Agent')
}
const releaseOptions = computed(() => [
  { title: t('全部'), value: '' },
  ...Object.entries(releaseStates).map(([value, state]) => ({ title: state.label, value })),
  { title: t('无发布版本'), value: 'unpublished' },
])

function releaseState(status: AgentReleaseStatus) {
  return releaseStates[status] ?? releaseStates.not_ready
}

/** The chip's tooltip, extended with the reason a node could not install. */
function releaseHint(agent: AgentOverview) {
  const release = agent.scriptRelease
  if (!release) return ''
  const hint = releaseState(release.status).hint
  return release.error ? `${hint}\n${release.error}` : hint
}

const retireTarget = ref<Agent | null>(null)
const retiring = ref(false)
const toggleTarget = ref<Agent | null>(null)
const updating = ref(false)
const maxCapacity = 256
const capacityTarget = ref<AgentOverview | null>(null)
const capacityDraft = ref<string | null>('')
const capacityOpen = computed({
  get: () => capacityTarget.value !== null,
  set: (value: boolean) => {
    if (!value && !updating.value) capacityTarget.value = null
  },
})
const capacityValue = computed(() => capacityDraft.value ? Number(capacityDraft.value) : null)
const capacityValid = computed(() => {
  const value = capacityValue.value
  return value === null || (Number.isInteger(value) && value >= 1 && value <= maxCapacity)
})

function agentAction(agent: Agent) {
  return agent.acceptsTasks ? t('停止接收新任务') : t('恢复接收任务')
}

function openRetire(agent: Agent) {
  if (agent.status !== 'offline') return
  retireTarget.value = agent
}

function openCapacity(agent: AgentOverview) {
  capacityTarget.value = agent
  capacityDraft.value = agent.capacityOverride == null ? '' : String(agent.capacityOverride)
}

const snackbar = reactive({
  open: false,
  message: '',
  color: 'success',
})

const retireOpen = computed({
  get: () => retireTarget.value !== null,
  set: (value: boolean) => {
    if (!value && !retiring.value) retireTarget.value = null
  },
})

const toggleOpen = computed({
  get: () => toggleTarget.value !== null,
  set: (value: boolean) => {
    if (!value && !updating.value) toggleTarget.value = null
  },
})

function notify(message: string, color = 'success') {
  snackbar.message = message
  snackbar.color = color
  snackbar.open = true
}

async function load() {
  lastListRequestAt = Date.now()
  loading.value = true
  error.value = null
  try {
    agents.value = await agentsApi.list()
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

async function reload() {
  await Promise.all([
    load(),
    agentsApi.heartbeatPolicy().then(policy => { heartbeatPolicy.value = policy }).catch(() => {}),
  ])
}

async function confirmRetire() {
  const target = retireTarget.value
  if (!target || retiring.value || loading.value) return
  retiring.value = true
  try {
    await agentsApi.retire(target.id)
    retireTarget.value = null
    await load()
    notify(t('退役节点记录已清理'))
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    retiring.value = false
  }
}

async function confirmToggle() {
  const target = toggleTarget.value
  if (!target || updating.value || loading.value) return
  const acceptsTasks = !target.acceptsTasks
  updating.value = true
  try {
    await agentsApi.setAcceptsTasks(target.id, acceptsTasks)
    const updated = agents.value.find(agent => agent.id === target.id)
    if (updated) updated.acceptsTasks = acceptsTasks
    toggleTarget.value = null
    await load()
    notify(acceptsTasks ? t('节点已恢复接收任务') : t('节点已停止接收新任务'))
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    updating.value = false
  }
}

async function saveCapacity() {
  const target = capacityTarget.value
  if (!target || !capacityValid.value || updating.value || loading.value) return
  updating.value = true
  try {
    await agentsApi.setCapacity(target.id, capacityValue.value)
    capacityTarget.value = null
    await load()
    notify(t('并发容量已保存'))
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    updating.value = false
  }
}

function canRefresh() {
  return !loading.value && !retiring.value && !updating.value
}

const refreshSecs = useAutoRefresh('agents', reload, canRefresh)

watch(() => pendingReports.value.size > 0, (hasPending, _, onCleanup) => {
  if (!hasPending) return
  now.value = Date.now()
  const timer = window.setInterval(() => {
    const time = Date.now()
    now.value = time
    if (!canRefresh() || time - lastListRequestAt < confirmingRefreshMs) return
    for (const report of pendingReports.value.values()) {
      const elapsed = time - report.checkAfter
      if (elapsed >= 0 && elapsed < confirmingWindowMs) {
        void load()
        break
      }
    }
  }, 1000)
  onCleanup(() => window.clearInterval(timer))
})
</script>

<style scoped>
.node-filter {
  flex: 1 1 140px;
}

.node-search {
  flex-basis: 240px;
}

.agent-table th {
  white-space: nowrap;
}

.agent-table td {
  padding-block: 8px;
}

.agent-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding: 5px 0;
  font-size: 0.83rem;
}

.agent-label {
  color: var(--app-faint);
  flex-shrink: 0;
}

.agent-display-label {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.release-summary {
  overflow-wrap: anywhere;
}

.agent-row > :last-child {
  min-width: 0;
  overflow-wrap: anywhere;
  text-align: end;
}
</style>
