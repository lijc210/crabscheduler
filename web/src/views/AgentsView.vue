<template>
  <div class="page-header">
    <div>
      <div class="page-title">执行节点</div>
      <div class="page-subtitle">Agent 进程注册后即可认领任务 · 每 5 秒自动刷新</div>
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

  <v-row v-if="agents.length > 0">
    <v-col v-for="agent in agents" :key="agent.id" cols="12" md="6" xl="4">
      <v-card class="surface-card h-100">
        <v-card-text class="pa-5">
          <div class="d-flex align-start ga-3">
            <v-avatar size="42" color="primary" variant="tonal">
              <v-icon icon="mdi-server" />
            </v-avatar>
            <div class="flex-grow-1 min-width-0">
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
              </div>
              <div class="text-caption text-medium-emphasis mono">
                {{ agent.hostname }} · {{ agent.os }}/{{ agent.arch }}
              </div>
            </div>
            <v-tooltip text="移除节点" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-delete-outline"
                  variant="text"
                  size="small"
                  color="error"
                  @click="removeTarget = agent"
                />
              </template>
            </v-tooltip>
          </div>

          <v-divider class="my-4" />

          <div class="agent-row">
            <span class="agent-label">并发容量</span>
            <span>{{ agent.capacity }}</span>
          </div>
          <div class="agent-row">
            <span class="agent-label">Agent 版本</span>
            <span class="mono">{{ agent.version }}</span>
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
            <span class="d-flex flex-wrap ga-1 justify-end">
              <v-chip
                v-for="(value, key) in agent.labels"
                :key="key"
                size="x-small"
                variant="tonal"
                color="secondary"
                label
              >
                {{ key }}={{ value }}
              </v-chip>
              <span v-if="Object.keys(agent.labels).length === 0" class="text-medium-emphasis">
                无
              </span>
            </span>
          </div>
        </v-card-text>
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
import { computed, onMounted, onUnmounted, reactive, ref } from 'vue'

import { agentsApi } from '@/api'
import type { Agent } from '@/types'
import { formatDateTime, formatRelative } from '@/utils/format'

const agents = ref<Agent[]>([])
const loading = ref(false)
const error = ref<string | null>(null)

const removeTarget = ref<Agent | null>(null)
const removing = ref(false)

const snackbar = reactive({
  open: false,
  message: '',
  color: 'success',
})

let timer: number | undefined

const removeOpen = computed({
  get: () => removeTarget.value !== null,
  set: (value: boolean) => {
    if (!value) removeTarget.value = null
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

onMounted(() => {
  void load()
  timer = window.setInterval(() => {
    void load()
  }, 5000)
})

onUnmounted(() => {
  if (timer) window.clearInterval(timer)
})
</script>

<style scoped>
.agent-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding: 5px 0;
  font-size: 0.83rem;
}

.agent-label {
  color: rgba(255, 255, 255, 0.45);
  flex-shrink: 0;
}

.min-width-0 {
  min-width: 0;
}
</style>