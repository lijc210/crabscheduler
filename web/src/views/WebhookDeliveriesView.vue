<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">回调记录</h1>
      <div class="page-subtitle">任务状态变化时发出的回调请求，点击行查看请求参数与接收端响应</div>
    </div>
    <div class="d-flex align-center flex-wrap ga-2">
      <RefreshIntervalSelect v-model="refreshSecs" />
      <v-btn variant="outlined" prepend-icon="mdi-refresh" :loading="loading" @click="load">刷新</v-btn>
    </div>
  </div>

  <RunNavTabs />

  <v-alert v-if="error" type="error" variant="tonal" class="mb-5" closable @click:close="error = null">
    {{ error }}
  </v-alert>

  <v-card class="surface-card mb-5">
    <v-card-text class="d-flex flex-wrap ga-3 align-center">
      <v-select v-model="filterOutcome" :items="outcomeOptions" label="结果" density="compact"
        variant="outlined" hide-details class="delivery-filter" />
      <v-select v-model="filterWebhook" :items="webhookOptions" label="回调" density="compact"
        variant="outlined" hide-details class="delivery-filter delivery-filter-wide" />
    </v-card-text>
  </v-card>

  <v-card class="surface-card">
    <ResponsiveTable label="回调记录列表">
      <thead>
        <tr>
          <th class="text-left">时间</th>
          <th class="text-left">回调</th>
          <th class="text-left">事件</th>
          <th class="text-left">执行记录</th>
          <th class="text-left">结果</th>
          <th class="text-left">HTTP</th>
          <th class="text-left">耗时</th>
        </tr>
      </thead>
      <tbody role="rowgroup">
        <tr
          v-for="item in deliveries"
          :key="item.id"
          class="hover-row"
          role="row"
          tabindex="0"
          @click="openDetail(item)"
          @keydown.enter.self="openDetail(item)"
        >
          <td role="cell" data-label="时间" class="text-medium-emphasis">{{ formatDateTime(item.createdAt) }}</td>
          <td role="cell">
            <div class="font-weight-medium">{{ item.webhookName || '—' }}</div>
            <div class="text-caption text-medium-emphasis url-cell" :title="item.url">{{ item.url }}</div>
          </td>
          <td role="cell" data-label="事件">
            {{ eventLabel(item.event) }}
            <div class="text-caption text-medium-emphasis mono">{{ item.event }}</div>
          </td>
          <td role="cell" data-label="执行记录" class="mono text-medium-emphasis">
            <span v-if="item.runId" :title="item.runId">{{ item.runId.slice(0, 8) }}</span>
            <span v-else>—</span>
            <div v-if="item.attempts > 1" class="text-caption text-medium-emphasis">第 {{ item.attempts }} 次尝试</div>
          </td>
          <td role="cell" data-label="结果">
            <v-chip :color="meta(item.outcome).color" size="small" variant="tonal"
              :prepend-icon="meta(item.outcome).icon">
              {{ meta(item.outcome).label }}
            </v-chip>
            <div v-if="item.error" class="text-caption text-error text-truncate error-cell" :title="item.error">
              {{ item.error }}
            </div>
          </td>
          <td role="cell" data-label="HTTP" class="mono text-medium-emphasis">{{ item.statusCode ?? '—' }}</td>
          <td role="cell" data-label="耗时" class="text-medium-emphasis">{{ formatDuration(item.durationMs) }}</td>
        </tr>
        <tr v-if="!loading && deliveries.length === 0" role="row">
          <td :colspan="7" role="cell">
            <div class="empty-hint">还没有回调记录。任务配置了回调通知并触发后，这里会显示每次请求的参数与结果。</div>
          </td>
        </tr>
      </tbody>
    </ResponsiveTable>

    <v-card-actions class="px-5 pb-4">
      <span class="text-caption text-medium-emphasis">第 {{ page }} / {{ pages }} 页 · 共 {{ total }} 条</span>
      <v-spacer />
      <v-btn icon="mdi-chevron-left" aria-label="上一页" variant="text" size="small"
        :disabled="offset === 0" @click="goPage(-1)" />
      <v-btn icon="mdi-chevron-right" aria-label="下一页" variant="text" size="small"
        :disabled="offset + limit >= total" @click="goPage(1)" />
    </v-card-actions>
  </v-card>

  <WebhookDeliveryDialog v-model="dialogOpen" :id="selectedId" />
</template>

<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'

import { webhooksApi } from '@/api/webhooks'
import { webhookDeliveriesApi } from '@/api/webhookDeliveries'
import RefreshIntervalSelect from '@/components/RefreshIntervalSelect.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import RunNavTabs from '@/components/RunNavTabs.vue'
import WebhookDeliveryDialog from '@/components/WebhookDeliveryDialog.vue'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import type { WebhookDelivery, WebhookDeliveryOutcome, WebhookOption } from '@/types'
import { formatDateTime, formatDuration } from '@/utils/format'

const deliveries = ref<WebhookDelivery[]>([])
const total = ref(0)
const loading = ref(false)
const error = ref<string | null>(null)

const limit = 25
const offset = ref(0)
const page = computed(() => Math.floor(offset.value / limit) + 1)
const pages = computed(() => Math.max(1, Math.ceil(total.value / limit)))

const filterOutcome = ref<WebhookDeliveryOutcome | ''>('')
const filterWebhook = ref('')
const hooks = ref<WebhookOption[]>([])

const outcomeOptions = [
  { title: '全部结果', value: '' },
  { title: '投递成功', value: 'succeeded' },
  { title: '失败（等待重试）', value: 'failed' },
  { title: '重试用尽', value: 'exhausted' },
  { title: '未发送', value: 'skipped' },
]

const webhookOptions = computed(() => [
  { title: '全部回调', value: '' },
  ...hooks.value.map((hook) => ({ title: hook.name, value: hook.id })),
])

const meta = (outcome: WebhookDeliveryOutcome) => ({
  succeeded: { label: '成功', color: 'success', icon: 'mdi-check-circle-outline' },
  failed: { label: '重试中', color: 'warning', icon: 'mdi-alert-outline' },
  exhausted: { label: '已放弃', color: 'error', icon: 'mdi-close-circle-outline' },
  skipped: { label: '未发送', color: 'default', icon: 'mdi-cancel' },
}[outcome])

const eventLabels: Record<string, string> = {
  started: '开始执行',
  succeeded: '执行成功',
  failed: '执行失败',
  test: '测试发送',
}

function eventLabel(event: string) {
  return eventLabels[event] ?? event
}

const selectedId = ref<number | null>(null)
const dialogOpen = ref(false)

function openDetail(item: WebhookDelivery) {
  selectedId.value = item.id
  dialogOpen.value = true
}

let requestId = 0

async function load() {
  const id = ++requestId
  loading.value = true
  error.value = null
  try {
    const result = await webhookDeliveriesApi.list({
      outcome: filterOutcome.value,
      webhookId: filterWebhook.value || undefined,
      limit,
      offset: offset.value,
    })
    if (id !== requestId) return
    deliveries.value = result.items
    total.value = result.total
  } catch (err) {
    if (id === requestId) error.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (id === requestId) loading.value = false
  }
}

function goPage(delta: number) {
  const next = offset.value + delta * limit
  if (next < 0) return
  offset.value = next
  void load()
}

watch([filterOutcome, filterWebhook], () => {
  offset.value = 0
  void load()
})

onMounted(async () => {
  try {
    hooks.value = await webhooksApi.options()
  } catch {
    // 回调筛选是辅助功能，加载失败时保持「全部回调」即可。
  }
})
const refreshSecs = useAutoRefresh('webhook-runs', load, () => !loading.value)
</script>

<style scoped>
.delivery-filter {
  flex: 1 1 160px;
  max-width: 200px;
  min-width: 0;
}

.delivery-filter-wide {
  flex-basis: 200px;
  max-width: 280px;
}

.url-cell {
  max-width: 280px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.error-cell {
  max-width: 220px;
}

@media (max-width: 599.98px) {
  .delivery-filter {
    flex-basis: 100%;
    max-width: none;
  }
}
</style>
