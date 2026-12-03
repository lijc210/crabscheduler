<template>
  <div class="settings-card-content px-4">
    <p class="text-body-2 text-medium-emphasis mb-4">各工作空间共用。任务可选择一个 Webhook 和要通知的事件。</p>
    <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
    <v-progress-linear v-if="loading" indeterminate />
    <v-btn v-else-if="!original" variant="tonal" @click="load">重试</v-btn>
    <v-form v-else @submit.prevent="save">
      <p v-if="!rows.length" class="text-body-2 text-medium-emphasis mb-3">尚未配置 Webhook。</p>
      <div class="d-flex align-center mb-3">
        <v-tabs v-model="activeTab" color="primary" show-arrows class="webhook-tabs flex-grow-1">
          <v-tab v-for="(row, index) in rows" :key="row.key" :value="row.key">
            {{ (row.name.trim() || `新 Webhook ${index + 1}`) + (row.enabled ? '' : '（已暂停）') }}
          </v-tab>
        </v-tabs>
        <v-btn icon="mdi-plus" variant="tonal" class="ml-2" aria-label="添加 Webhook" title="添加 Webhook"
          :disabled="saving || rows.length >= 50" @click="add" />
      </div>
      <v-window v-if="rows.length" v-model="activeTab" :touch="false">
        <v-window-item v-for="(row, index) in rows" :key="row.key" :value="row.key">
          <div class="border rounded pa-3">
            <div class="settings-field-stack">
              <v-text-field v-model="row.name" label="名称" maxlength="100" :disabled="saving" required />
              <v-text-field v-model="row.url" label="回调地址" placeholder="https://example.com/webhook"
                type="url" autocomplete="off" maxlength="4096" :disabled="saving" required />
              <v-textarea v-model="row.headers" label="自定义请求头（JSON 对象）" :placeholder="headersPlaceholder"
                hint='默认 {}。值须为字符串，例如 {"Authorization":"Bearer …","X-API-Key":"…"}。'
                persistent-hint rows="3" :disabled="saving" />
            </div>
            <div class="d-flex flex-wrap align-center ga-1">
              <v-btn color="error" variant="text" :disabled="saving || row.inUse" @click="remove(index)">移除此 Webhook</v-btn>
              <v-switch v-model="row.enabled" color="primary" density="compact" hide-details
                :label="row.enabled ? '通知已启用' : '通知已暂停'" class="ml-2" :disabled="saving" />
              <v-btn variant="text" prepend-icon="mdi-send-outline" :disabled="saving || !row.url.trim()"
                :loading="testingKey === row.key" @click="testSend(row)">测试发送</v-btn>
            </div>
            <div v-if="row.inUse" class="text-caption text-medium-emphasis">
              正被任务、工作流或默认通知使用，先解除引用后才能移除。
            </div>
            <div class="text-caption text-medium-emphasis">
              测试发送用当前填写的地址和请求头直接发一条 test 事件，不必先保存。暂停期间不发送任何通知，已排队的事件会在恢复后继续投递。
            </div>
          </div>
        </v-window-item>
      </v-window>
      <div class="d-flex flex-wrap align-center ga-3 mt-4 mb-2">
        <div class="flex-grow-1">
          <div class="text-subtitle-2 font-weight-medium">新建任务与工作流的默认通知</div>
          <div class="text-caption text-medium-emphasis">{{ defaultsSummary }}</div>
        </div>
        <v-btn variant="tonal" prepend-icon="mdi-cog-outline" :disabled="saving || defaultsSaving"
          @click="openDefaultsDialog">配置默认通知</v-btn>
      </div>
      <v-card-actions class="settings-actions flush-inline flex-wrap px-0 pb-0">
        <v-btn variant="text" :disabled="!dirty || saving" @click="reset">撤销未保存修改</v-btn>
        <v-spacer />
        <v-btn type="submit" color="primary" variant="flat" :disabled="!dirty || saving" :loading="saving">保存回调配置</v-btn>
      </v-card-actions>
    </v-form>

    <v-dialog v-model="defaultsDialogOpen" max-width="560" :persistent="defaultsSaving">
      <v-card>
        <v-card-title class="pt-5 px-6">新建任务与工作流的默认通知</v-card-title>
        <v-card-text class="px-6">
          <p class="text-body-2 text-medium-emphasis mb-4">
            默认值仅用于新建表单；编辑已有任务或工作流时会保留原设置。
          </p>
          <v-select v-model="defaultWebhookSelection" :items="defaultChannelOptions" label="默认通知渠道"
            :disabled="defaultsSaving" hide-details="auto" class="mb-3" />
          <v-select v-model="defaultsDraft.events" :items="defaultEventOptions" label="默认通知事件"
            multiple chips :disabled="defaultsSaving" hide-details="auto" />
        </v-card-text>
        <v-card-actions class="px-6 pb-5">
          <v-spacer />
          <v-btn variant="text" :disabled="defaultsSaving" @click="defaultsDialogOpen = false">取消</v-btn>
          <v-btn color="primary" variant="flat" :loading="defaultsSaving"
            :disabled="!defaultsDirty || (defaultsDraft.webhookId !== null && !defaultsDraft.events.length)"
            @click="saveDefaults">保存默认通知</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { webhooksApi, type WebhookInput, type WebhookSettingsEntry } from '@/api/webhooks'
import { settingsApi } from '@/api/settings'
import type { NotificationEvent, Webhook, WebhookDefaults } from '@/types'

const emit = defineEmits<{ notify: [message: string, color?: 'success' | 'error'] }>()

interface WebhookDraft {
  key: number
  id?: string
  name: string
  url: string
  headers: string
  enabled: boolean
  inUse: boolean
}

const original = ref<WebhookSettingsEntry[]>()
const rows = ref<WebhookDraft[]>([])
const defaults = ref<WebhookDefaults>({ webhookId: null, events: ['started', 'succeeded', 'failed'] })
const defaultsDraft = ref<WebhookDefaults>({ webhookId: null, events: ['started', 'succeeded', 'failed'] })
const originalDefaults = ref<WebhookDefaults>()
const activeTab = ref<number | null>(null)
const loading = ref(false)
const saving = ref(false)
const defaultsSaving = ref(false)
const defaultsDialogOpen = ref(false)
const testingKey = ref<number | null>(null)
const error = ref('')
let nextKey = 0
const headersPlaceholder = '{\n  "Authorization": "Bearer …"\n}'
const defaultEventOptions: { title: string; value: NotificationEvent }[] = [
  { title: '开始', value: 'started' },
  { title: '执行成功', value: 'succeeded' },
  { title: '执行失败（含超时）', value: 'failed' },
]
const defaultChannelOptions = computed(() => [
  { title: '不发送通知', value: '' },
  ...(original.value ?? []).map(hook => ({ title: hook.name, value: hook.id })),
])
const defaultWebhookSelection = computed({
  get: () => defaultsDraft.value.webhookId ?? '',
  set: (webhookId: string) => { defaultsDraft.value.webhookId = webhookId || null },
})
const defaultsDirty = computed(() => JSON.stringify(defaultsDraft.value) !== JSON.stringify(originalDefaults.value))
const defaultsSummary = computed(() => {
  const channel = original.value?.find(hook => hook.id === defaults.value.webhookId)?.name ?? '不发送通知'
  const events = defaults.value.events.map(event => defaultEventOptions.find(option => option.value === event)?.title ?? event)
  return `${channel} · ${events.length ? events.join('、') : '未选择通知事件'}`
})

function parseHeaders(raw: string): Record<string, string> {
  let parsed: unknown
  try {
    parsed = JSON.parse(raw.trim() || '{}')
  } catch {
    throw new Error('请求头须为有效的 JSON 对象，例如 {"Authorization":"Bearer …"}。')
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)
    || !Object.values(parsed).every(value => typeof value === 'string')) {
    throw new Error('请求头须为 JSON 字符串对象，例如 {"Authorization":"Bearer …"}。')
  }
  return parsed as Record<string, string>
}

const input = computed<WebhookInput[] | null>(() => {
  try {
    return rows.value.map(({ id, name, url, headers, enabled }) => ({
      id,
      name,
      url,
      enabled,
      headers: parseHeaders(headers),
    }))
  } catch {
    return null
  }
})
const hooksDirty = computed(() => input.value === null || JSON.stringify(input.value) !== JSON.stringify(
  (original.value ?? []).map(({ id, name, url, headers, enabled }) => ({ id, name, url, enabled, headers })),
))
const dirty = computed(() => hooksDirty.value)

function resetRows() {
  const activeRow = rows.value.find(row => row.key === activeTab.value)
  rows.value = (original.value ?? []).map(hook => ({
    ...hook,
    key: rows.value.find(row => row.id === hook.id)?.key
      ?? rows.value.find(row => !row.id && row.name === hook.name && row.url === hook.url)?.key
      ?? nextKey++,
    headers: JSON.stringify(hook.headers ?? {}, null, 2),
    inUse: hook.inUse,
  }))
  activeTab.value = rows.value.find(row => row.id === activeRow?.id)?.key
    ?? rows.value.find(row => row.name === activeRow?.name && row.url === activeRow?.url)?.key
    ?? rows.value[0]?.key
    ?? null
  error.value = ''
}

function reset() {
  resetRows()
  if (originalDefaults.value) {
    defaults.value = {
      webhookId: originalDefaults.value.webhookId,
      events: [...originalDefaults.value.events],
    }
  }
}

function openDefaultsDialog() {
  defaultsDraft.value = {
    webhookId: defaults.value.webhookId,
    events: [...defaults.value.events],
  }
  defaultsDialogOpen.value = true
}

function add() {
  const key = nextKey++
  rows.value.push({ key, name: '', url: '', headers: '{}', enabled: true, inUse: false })
  activeTab.value = key
}

function remove(index: number) {
  const wasActive = rows.value[index]?.key === activeTab.value
  rows.value.splice(index, 1)
  if (wasActive) activeTab.value = rows.value[Math.min(index, rows.value.length - 1)]?.key ?? null
}

async function testSend(row: WebhookDraft) {
  const url = row.url.trim()
  if (testingKey.value !== null || !url) return
  testingKey.value = row.key
  try {
    const headers = parseHeaders(row.headers)
    await webhooksApi.test(url, headers)
    emit('notify', `测试通知已发送到 ${url}，请到接收方确认收到 test 事件。`)
  } catch (err) {
    emit('notify', `测试发送失败：${err instanceof Error ? err.message : String(err)}`, 'error')
  } finally {
    testingKey.value = null
  }
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    const [hooks, webhookDefaults] = await Promise.all([
      webhooksApi.list(),
      settingsApi.getWebhookDefaults(),
    ])
    original.value = hooks
    originalDefaults.value = webhookDefaults
    reset()
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

async function save() {
  const payload = input.value
  if (!payload && hooksDirty.value) {
    emit('notify', '请求头须为 JSON 对象，且所有值都必须是字符串。', 'error')
    return
  }
  saving.value = true
  try {
    if (hooksDirty.value && payload) {
      original.value = await webhooksApi.save(payload)
      resetRows()
      originalDefaults.value = await settingsApi.getWebhookDefaults()
      defaults.value = {
        webhookId: originalDefaults.value.webhookId,
        events: [...originalDefaults.value.events],
      }
    }
    emit('notify', '回调通知配置已保存。')
  } catch (err) {
    emit('notify', err instanceof Error ? err.message : String(err), 'error')
  } finally {
    saving.value = false
  }
}

async function saveDefaults() {
  if (!defaultsDirty.value || defaultsSaving.value) return
  defaultsSaving.value = true
  try {
    originalDefaults.value = await settingsApi.saveWebhookDefaults(defaultsDraft.value)
    defaults.value = {
      webhookId: originalDefaults.value.webhookId,
      events: [...originalDefaults.value.events],
    }
    defaultsDraft.value = {
      webhookId: originalDefaults.value.webhookId,
      events: [...originalDefaults.value.events],
    }
    defaultsDialogOpen.value = false
    emit('notify', '新建任务与工作流的默认通知已保存。')
  } catch (err) {
    emit('notify', err instanceof Error ? err.message : String(err), 'error')
  } finally {
    defaultsSaving.value = false
  }
}

onMounted(load)
</script>

<style scoped>
.webhook-tabs {
  min-width: 0;
}

</style>
