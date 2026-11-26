<template>
  <div class="page-header">
    <div class="d-flex align-center flex-wrap ga-2">
      <h1 class="page-title">执行节点</h1>
      <v-btn variant="text" size="small" :append-icon="showPolicy ? 'mdi-chevron-up' : 'mdi-chevron-down'"
        :aria-expanded="showPolicy" aria-controls="agent-policy" @click="showPolicy = !showPolicy">
        同步与心跳说明
      </v-btn>
    </div>
    <div class="d-flex align-center flex-wrap ga-2">
      <RefreshIntervalSelect v-model="refreshSecs" />
      <v-btn variant="outlined" :prepend-icon="listView ? 'mdi-view-grid-outline' : 'mdi-view-list-outline'"
        @click="listView = !listView">
        {{ listView ? '卡片视图' : '列表视图' }}
      </v-btn>
    </div>
    <div v-show="showPolicy" id="agent-policy" class="w-100">
      <div class="page-subtitle">脚本发布后，节点下次联系服务端时自动拉取</div>
      <div class="page-subtitle">停止接收新任务不影响节点心跳，已领取的任务仍会执行并回传结果。</div>
      <template v-if="heartbeatPolicy">
        <div class="page-subtitle">
          Agent 上报间隔：{{ heartbeatPolicy.pollIntervalSecs }} 秒（服务端统一配置）
        </div>
        <div class="page-subtitle">
          离线检测：每 {{ heartbeatPolicy.checkIntervalSecs }} 秒检查一次，超过 {{ heartbeatPolicy.offlineAfterSecs }} 秒未联系即判为离线（所有节点）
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

  <ResponsiveTable v-if="agents.length > 0 && listView" density="compact" class="surface-card agent-table"
    label="执行节点列表">
    <thead>
      <tr>
        <th scope="col">节点</th>
        <th scope="col">状态</th>
        <th scope="col">本地脚本版本</th>
        <th scope="col">当前发布版本</th>
        <th scope="col">最近心跳</th>
        <th scope="col">注册时间</th>
        <th scope="col">并发容量</th>
        <th scope="col">Agent 版本</th>
        <th scope="col">标签</th>
        <th scope="col">操作</th>
      </tr>
    </thead>
    <tbody role="rowgroup">
      <tr v-for="agent in agents" :key="agent.id" role="row">
        <td role="cell">
          <span class="font-weight-medium">{{ agent.name }}</span>
          <div class="text-caption text-medium-emphasis mono">{{ agent.hostname }} · {{ agent.os }}/{{ agent.arch }}</div>
        </td>
        <td role="cell" data-label="状态">
          <div class="d-flex align-center flex-wrap ga-1">
            <v-chip :color="agent.status === 'online' ? 'success' : 'grey'" size="x-small" variant="tonal" label>
              {{ agent.status === 'online' ? '在线' : '离线' }}
            </v-chip>
            <v-chip :color="agent.acceptsTasks ? 'primary' : 'warning'" size="x-small" variant="tonal" label>
              {{ agent.acceptsTasks ? '接收任务' : '停止接收' }}
            </v-chip>
          </div>
        </td>
        <td role="cell" data-label="本地脚本版本">
          <div v-if="agent.localScriptRelease">
            <code :title="agent.localScriptRelease.versionId">{{ agent.localScriptRelease.versionId.slice(0, 12) }}</code>
            <div class="text-caption text-medium-emphasis">{{ formatDateTime(agent.localScriptRelease.publishedAt) }}</div>
            <div class="text-caption release-summary">{{ agent.localScriptRelease.summary || '—' }}</div>
          </div>
          <span v-else class="text-medium-emphasis">—</span>
        </td>
        <td role="cell" data-label="当前发布版本">
          <div v-if="agent.scriptRelease" class="d-flex align-center flex-wrap ga-2">
            <code :title="agent.scriptRelease.versionId">{{ agent.scriptRelease.versionId.slice(0, 12) }}</code>
            <v-chip :color="agent.status === 'offline' ? 'grey' : releaseState(agent.scriptRelease.status).color"
              :title="releaseState(agent.scriptRelease.status).hint" size="x-small" variant="tonal" label>
              {{ releaseState(agent.scriptRelease.status).label }}
            </v-chip>
          </div>
          <span v-else class="text-medium-emphasis">无发布版本</span>
        </td>
        <td role="cell" data-label="最近心跳" :title="formatDateTime(agent.lastHeartbeatAt)">{{ formatRelative(agent.lastHeartbeatAt) }}</td>
        <td role="cell" data-label="注册时间">{{ formatDateTime(agent.registeredAt) }}</td>
        <td role="cell" data-label="并发容量">{{ agent.capacity }}</td>
        <td role="cell" data-label="Agent 版本" class="mono">{{ agent.version }}</td>
        <td role="cell" data-label="标签">
          <span v-if="agent.label" class="agent-display-label">{{ agent.label }}</span>
          <span v-else class="text-medium-emphasis">无</span>
        </td>
        <td role="cell">
          <div class="d-flex align-center flex-wrap ga-1">
            <v-btn v-if="isAdmin" :icon="agent.acceptsTasks ? 'mdi-pause-circle-outline' : 'mdi-play-circle-outline'"
              variant="text" size="small" :color="agent.acceptsTasks ? 'warning' : 'primary'"
              :aria-label="`${agentAction(agent)}：${agent.name}`" :title="agentAction(agent)"
              @click="toggleTarget = agent" />
            <v-btn v-if="canRemove(agent)" icon="mdi-delete-outline" variant="text" size="small" color="error"
              :aria-label="`移除节点 ${agent.name}`" title="移除节点" @click="removeTarget = agent" />
          </div>
        </td>
      </tr>
    </tbody>
  </ResponsiveTable>

  <v-row v-else-if="agents.length > 0">
    <v-col v-for="agent in agents" :key="agent.id" cols="12" md="6" xl="4">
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
                  :color="agent.status === 'online' ? 'success' : 'grey'"
                  size="x-small"
                  variant="tonal"
                  label
                >
                  {{ agent.status === 'online' ? '在线' : '离线' }}
                </v-chip>
                <v-chip :color="agent.acceptsTasks ? 'primary' : 'warning'" size="x-small" variant="tonal" label>
                  {{ agent.acceptsTasks ? '接收任务' : '停止接收' }}
                </v-chip>
              </div>
              <div class="text-caption text-medium-emphasis mono">
                {{ agent.hostname }} · {{ agent.os }}/{{ agent.arch }}
              </div>
            </div>
            <v-tooltip v-if="canRemove(agent)" text="移除节点" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-delete-outline"
                  variant="text"
                  size="small"
                  color="error"
                  :aria-label="`移除节点 ${agent.name}`"
                  @click="removeTarget = agent"
                />
              </template>
            </v-tooltip>
          </div>

          <v-divider class="my-4" />

          <div class="agent-row">
            <span class="agent-label" title="节点最近一次报告已安装并校验的脚本版本">本地脚本版本</span>
            <code v-if="agent.localScriptRelease" :title="agent.localScriptRelease.versionId">{{ agent.localScriptRelease.versionId.slice(0, 12) }}</code>
            <span v-else class="text-medium-emphasis">—</span>
          </div>
          <template v-if="agent.localScriptRelease">
            <div class="agent-row">
              <span class="agent-label">本地版本发布时间</span>
              <span>{{ formatDateTime(agent.localScriptRelease.publishedAt) }}</span>
            </div>
            <div class="agent-row align-start">
              <span class="agent-label">版本描述</span>
              <span class="text-end release-summary">{{ agent.localScriptRelease.summary || '—' }}</span>
            </div>
          </template>
          <div class="agent-row">
            <span class="agent-label">并发容量</span>
            <span>{{ agent.capacity }}</span>
          </div>
          <div class="agent-row">
            <span class="agent-label">Agent 版本</span>
            <span class="mono">{{ agent.version }}</span>
          </div>
          <div class="agent-row">
            <span class="agent-label">当前发布版本</span>
            <span v-if="agent.scriptRelease" class="d-flex flex-wrap ga-2 align-center justify-end">
              <code :title="agent.scriptRelease.versionId">{{ agent.scriptRelease.versionId.slice(0, 12) }}</code>
              <v-chip
                :color="agent.status === 'offline' ? 'grey' : releaseState(agent.scriptRelease.status).color"
                :title="releaseState(agent.scriptRelease.status).hint"
                size="x-small"
                variant="tonal"
                label
              >
                {{ releaseState(agent.scriptRelease.status).label }}
              </v-chip>
            </span>
            <span v-else class="text-medium-emphasis">无发布版本</span>
          </div>
          <div class="agent-row">
            <span class="agent-label">最近心跳</span>
            <span :title="formatDateTime(agent.lastHeartbeatAt)">
              {{ formatRelative(agent.lastHeartbeatAt) }}
            </span>
          </div>
          <div class="agent-row">
            <span class="agent-label">注册时间</span>
            <span>{{ formatDateTime(agent.registeredAt) }}</span>
          </div>
          <div class="agent-row align-start">
            <span class="agent-label">标签</span>
            <span v-if="agent.label" class="agent-display-label text-end">{{ agent.label }}</span>
            <span v-else class="text-medium-emphasis">无</span>
          </div>
        </v-card-text>
        <v-card-actions v-if="isAdmin" class="px-5 pb-4 pt-0">
          <v-spacer />
          <v-btn :prepend-icon="agent.acceptsTasks ? 'mdi-pause-circle-outline' : 'mdi-play-circle-outline'"
            variant="tonal" :color="agent.acceptsTasks ? 'warning' : 'primary'"
            @click="toggleTarget = agent">{{ agentAction(agent) }}</v-btn>
        </v-card-actions>
      </v-card>
    </v-col>
  </v-row>

  <v-card v-else-if="!loading" class="surface-card">
    <div class="empty-hint">
      <v-icon icon="mdi-server-plus" size="44" class="mb-3" />
      <div class="text-subtitle-1 font-weight-medium mb-2">还没有执行节点</div>
      <p class="mb-4">在任意机器上启动 Agent 并指向控制中心：</p>
      <pre class="code-block text-left mono">cargo run -p cs-agent -- \
  --server-url http://127.0.0.1:8080 \
  --token dev-agent-token-change-me \
  --labels env=dev</pre>
      <p class="mt-4 text-caption">
        Agent 会自动注册并持续轮询队列；节点标签用于匹配任务的标签要求。
      </p>
    </div>
  </v-card>

  <v-dialog v-model="toggleOpen" max-width="440" :persistent="updating">
    <v-card v-if="toggleTarget">
      <v-card-title class="pt-5 px-6">{{ agentAction(toggleTarget) }}</v-card-title>
      <v-card-text class="px-6 break-anywhere">
        <p>确认对 <strong>{{ toggleTarget.name }}</strong> {{ agentAction(toggleTarget) }}？</p>
        <p v-if="toggleTarget.acceptsTasks" class="mt-2">
          已领取的任务会继续执行并回传结果，节点心跳不受影响。仅绑定此节点的待执行任务会继续排队。
        </p>
        <p v-else class="mt-2">节点在线后即可继续领取新任务。</p>
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="updating" @click="toggleTarget = null">取消</v-btn>
        <v-btn :color="toggleTarget.acceptsTasks ? 'warning' : 'primary'" :loading="updating"
          :disabled="loading" @click="confirmToggle">确认</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="removeOpen" max-width="440">
    <v-card>
      <v-card-title class="pt-5 px-6">移除节点</v-card-title>
      <v-card-text class="px-6">
        确认移除 <strong>{{ removeTarget?.name }}</strong>？
        该节点需要重新注册后才能继续认领任务。
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="removing" @click="removeTarget = null">取消</v-btn>
        <v-btn color="error" :loading="removing" @click="confirmRemove">移除</v-btn>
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
import { computed, reactive, ref } from 'vue'

import { agentsApi } from '@/api'
import { canWriteWorkspace, isAdmin } from '@/api/auth'
import RefreshIntervalSelect from '@/components/RefreshIntervalSelect.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import { usePagePreference } from '@/composables/usePagePreference'
import type { Agent, AgentHeartbeatPolicy, AgentOverview, AgentReleaseStatus } from '@/types'
import { formatDateTime, formatRelative } from '@/utils/format'

const agents = ref<AgentOverview[]>([])
const heartbeatPolicy = ref<AgentHeartbeatPolicy | null>(null)
const loading = ref(false)
const error = ref<string | null>(null)
const listView = usePagePreference('agents', 'listView', false, [false, true])
const showPolicy = ref(false)

const releaseStates: Record<AgentReleaseStatus, { label: string; color: string; hint: string }> = {
  ready: { label: '已就绪', color: 'success', hint: '节点已报告完成此版本的安装和校验' },
  not_ready: { label: '待拉取', color: 'grey', hint: '节点尚未确认此版本就绪' },
  failed: { label: '拉取失败', color: 'error', hint: '节点最近一次安装或校验此版本失败，将自动重试' },
}

function releaseState(status: AgentReleaseStatus) {
  return releaseStates[status] ?? releaseStates.not_ready
}

const removeTarget = ref<Agent | null>(null)
const removing = ref(false)
const toggleTarget = ref<Agent | null>(null)
const updating = ref(false)

function agentAction(agent: Agent) {
  return agent.acceptsTasks ? '停止接收新任务' : '恢复接收任务'
}

function canRemove(agent: Agent) {
  return isAdmin.value || (canWriteWorkspace.value && agent.acceptsTasks)
}

const snackbar = reactive({
  open: false,
  message: '',
  color: 'success',
})

const removeOpen = computed({
  get: () => removeTarget.value !== null,
  set: (value: boolean) => {
    if (!value) removeTarget.value = null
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

async function confirmRemove() {
  if (!removeTarget.value) return
  removing.value = true
  try {
    await agentsApi.remove(removeTarget.value.id)
    removeTarget.value = null
    await load()
    notify('节点已移除')
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    removing.value = false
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
    notify(acceptsTasks ? '节点已恢复接收任务' : '节点已停止接收新任务')
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    updating.value = false
  }
}

const refreshSecs = useAutoRefresh('agents', reload, () => !loading.value && !removing.value && !updating.value)
</script>

<style scoped>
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
