<template>
  <div class="settings-card-content px-4">
    <p class="text-body-2 text-medium-emphasis mb-4">{{ $t('各工作空间共用。任务可选择一个 Webhook 和要通知的事件。') }}</p>
    <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
    <v-progress-linear v-if="loading" indeterminate />
    <v-btn v-else-if="!original" variant="tonal" @click="load">{{ $t('重试') }}</v-btn>
    <v-form v-else @submit.prevent="save">
      <p v-if="!rows.length" class="text-body-2 text-medium-emphasis mb-3">{{ $t('尚未配置 Webhook。') }}</p>
      <div class="d-flex align-center mb-3">
        <v-tabs v-model="activeTab" color="primary" show-arrows class="webhook-tabs flex-grow-1">
          <v-tab v-for="(row, index) in rows" :key="row.key" :value="row.key">
            {{ (row.name.trim() || $t('新 Webhook') + (index + 1)) + (row.enabled ? '' : $t('（已暂停）')) }}
          </v-tab>
        </v-tabs>
        <v-btn icon="mdi-plus" variant="tonal" class="ml-2" :aria-label="$t('添加 Webhook')" :title="$t('添加 Webhook')"
          :disabled="saving || rows.length >= 50" @click="add" />
      </div>
      <v-window v-if="rows.length" v-model="activeTab" :touch="false">
        <v-window-item v-for="(row, index) in rows" :key="row.key" :value="row.key">
          <div class="border rounded pa-3">
            <div class="settings-field-stack">
              <v-text-field v-model="row.name" :label="$t('名称')" maxlength="100" :disabled="saving" required />
              <v-text-field v-model="row.url" :label="$t('回调地址')" placeholder="https://example.com/webhook"
                type="url" autocomplete="off" maxlength="4096" :disabled="saving" required />
              <v-textarea v-model="row.headers" :label="$t('自定义请求头（JSON 对象）')" :placeholder="headersPlaceholder"
                :hint="$t('默认 {}。值须为字符串，例如 {&quot;Authorization&quot;:&quot;Bearer …&quot;}，可插入占位符。')"
                persistent-hint rows="3" :disabled="saving" />
              <div>
                <v-switch v-model="row.bodyEnabled" color="primary" density="compact" hide-details
                  :label="$t('自定义请求体')" :disabled="saving" />
                <div class="text-caption text-medium-emphasis mb-2">{{ $t('关闭时发送内置的事件 JSON；开启后按下面的模板和内容类型发送。') }}</div>
                <template v-if="row.bodyEnabled">
                  <v-select v-model="row.contentType" :items="bodyFormatOptions" :label="$t('内容类型')" density="compact"
                    hide-details="auto" :disabled="saving" />
                  <v-textarea v-model="row.body" :label="$t('请求体模板')" :placeholder="bodyPlaceholder"
                    :hint="bodyHint" persistent-hint rows="6" spellcheck="false" class="mt-3 webhook-body-input"
                    :disabled="saving" />
                </template>
              </div>
            </div>
            <div class="d-flex flex-wrap align-center ga-1">
              <v-btn color="error" variant="text" :disabled="saving || row.inUse" @click="remove(index)">{{ $t('移除此 Webhook') }}</v-btn>
              <v-switch v-model="row.enabled" color="primary" density="compact" hide-details
                :label="row.enabled ? $t('通知已启用') : $t('通知已暂停')" class="ml-2" :disabled="saving" />
              <v-btn variant="text" class="text-none" prepend-icon="mdi-help-circle-outline"
                :disabled="saving" @click="placeholdersOpen = true">{{ $t('占位符说明') }}</v-btn>
              <v-btn variant="text" prepend-icon="mdi-send-outline" :disabled="saving || !row.url.trim()"
                :loading="testingKey === row.key" @click="testSend(row)">{{ $t('测试发送') }}</v-btn>
            </div>
            <div v-if="row.inUse" class="text-caption text-medium-emphasis">{{ $t('正被任务、工作流或默认通知使用，先解除引用后才能移除。') }}</div>
            <div class="text-caption text-medium-emphasis">{{ $t('测试发送用当前填写的地址、请求头和请求体直接发一条 test 事件，不必先保存。暂停期间不发送任何通知，已排队的事件会在恢复后继续投递。') }}</div>
          </div>
        </v-window-item>
      </v-window>
      <div class="d-flex flex-wrap align-center ga-3 mt-4 mb-2">
        <div class="flex-grow-1">
          <div class="text-subtitle-2 font-weight-medium">{{ $t('新建任务与工作流的默认通知') }}</div>
          <div class="text-caption text-medium-emphasis">{{ defaultsSummary }}</div>
        </div>
        <v-btn variant="tonal" prepend-icon="mdi-cog-outline" :disabled="saving || defaultsSaving"
          @click="openDefaultsDialog">{{ $t('配置默认通知') }}</v-btn>
      </div>
      <v-card-actions class="settings-actions flush-inline flex-wrap px-0 pb-0">
        <v-btn variant="text" :disabled="!dirty || saving" @click="reset">{{ $t('撤销未保存修改') }}</v-btn>
        <v-spacer />
        <v-btn type="submit" color="primary" variant="flat" :disabled="!dirty || saving" :loading="saving">{{ $t('保存回调配置') }}</v-btn>
      </v-card-actions>
    </v-form>

    <v-dialog v-model="placeholdersOpen" max-width="620" scrollable>
      <v-card>
        <v-card-title class="pt-5 px-6">{{ $t('占位符') }}</v-card-title>
        <v-card-text class="px-6">
          <p class="text-body-2 mb-3">{{ $t('写成') }}<code>{{ $t('{body.字段名}') }}</code>{{ $t('，从事件 JSON 取值，支持点号嵌套（如') }}<code>{body.run.id}</code>）。
            {{ $t('请求头和请求体都能用。') }}
          </p>
          <ul class="text-caption text-medium-emphasis mb-4 pl-4">
            <li>{{ $t('值按内容类型转义后插入：JSON 转义引号与换行，表单做 URL 编码，纯文本原样；请求头里的换行折成空格。') }}</li>
            <li>{{ $t('不带') }}<code>body.</code>{{ $t('前缀的花括号、以及事件里没有的字段都按原文发送，接收端自己的') }}<code>{}</code>{{ $t('语法不会被吃掉。') }}</li>
            <li>{{ $t('事件 JSON 以后新增字段，这里直接用即可，不必等页面更新。') }}</li>
          </ul>
          <p class="text-body-2 font-weight-medium mb-2">{{ $t('示例') }}</p>
          <pre class="webhook-placeholder-example mb-4">{{ placeholderExample }}</pre>
          <p class="text-body-2 font-weight-medium mb-2">{{ $t('事件字段') }}</p>
          <div v-for="field in placeholders" :key="field.key" class="d-flex align-start ga-2 mb-1">
            <code class="text-caption flex-shrink-0">{{ field.key }}</code>
            <span class="text-caption text-medium-emphasis flex-grow-1">{{ field.hint }}</span>
          </div>
        </v-card-text>
        <v-card-actions class="px-6 pb-5">
          <v-spacer />
          <v-btn variant="text" @click="placeholdersOpen = false">{{ $t('关闭') }}</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>

    <v-dialog v-model="defaultsDialogOpen" max-width="640" :persistent="defaultsSaving">
      <v-card>
        <v-card-title class="pt-5 px-6">{{ $t('新建任务与工作流的默认通知') }}</v-card-title>
        <v-card-text class="px-6">
          <p class="text-body-2 text-medium-emphasis mb-4">{{ $t('默认值仅用于新建表单；编辑已有任务或工作流时会保留原设置。') }}</p>
          <div v-for="(entry, index) in defaultsDraft.webhooks" :key="index" class="d-flex align-start ga-2 mb-3">
            <v-select v-model="entry.webhookId" :items="entryChannelOptions(index)" :label="$t('默认通知渠道')"
              :disabled="defaultsSaving" hide-details="auto" class="flex-grow-1" />
            <v-select v-model="entry.events" :items="defaultEventOptions" :label="$t('默认通知事件')"
              multiple chips :disabled="defaultsSaving" hide-details="auto" class="flex-grow-1" />
            <v-btn icon="mdi-close" variant="text" size="small" :aria-label="$t('移除此通知')"
              :title="$t('移除此通知')" :disabled="defaultsSaving" class="mt-1"
              @click="defaultsDraft.webhooks.splice(index, 1)" />
          </div>
          <v-btn variant="tonal" prepend-icon="mdi-plus" :disabled="defaultsSaving"
            @click="defaultsDraft.webhooks.push({ webhookId: '', events: ['started', 'succeeded', 'failed'] })">
            {{ $t('添加通知') }}
          </v-btn>
        </v-card-text>
        <v-card-actions class="px-6 pb-5">
          <v-spacer />
          <v-btn variant="text" :disabled="defaultsSaving" @click="defaultsDialogOpen = false">{{ $t('取消') }}</v-btn>
          <v-btn color="primary" variant="flat" :loading="defaultsSaving"
            :disabled="!defaultsDirty || defaultsIncomplete"
            @click="saveDefaults">{{ $t('保存默认通知') }}</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { webhooksApi, type WebhookInput, type WebhookSettingsEntry } from '@/api/webhooks'
import { settingsApi } from '@/api/settings'
import type { NotificationEvent, Webhook, WebhookBodyFormat, WebhookDefaults } from '@/types'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const emit = defineEmits<{ notify: [message: string, color?: 'success' | 'error'] }>()

interface WebhookDraft {
  key: number
  id?: string
  name: string
  url: string
  headers: string
  body: string
  bodyEnabled: boolean
  contentType: WebhookBodyFormat
  enabled: boolean
  inUse: boolean
}

const original = ref<WebhookSettingsEntry[]>()
const rows = ref<WebhookDraft[]>([])
const defaults = ref<WebhookDefaults>({ webhooks: [] })
const defaultsDraft = ref<WebhookDefaults>({ webhooks: [] })
const originalDefaults = ref<WebhookDefaults>()
const activeTab = ref<number | null>(null)
const loading = ref(false)
const saving = ref(false)
const defaultsSaving = ref(false)
const defaultsDialogOpen = ref(false)
const placeholdersOpen = ref(false)
const testingKey = ref<number | null>(null)
const error = ref('')
let nextKey = 0
const headersPlaceholder = '{\n  "Authorization": "Bearer …"\n}'
const bodyPlaceholder = '{\n  "title": "{body.title}",\n  "body": "{body.message}"\n}'
const bodyHint = computed(() => t('留空等价于关闭自定义请求体，可插入占位符。'))
const placeholderExample = '{\n  "title": "{body.title}",\n  "body": "{body.message}"\n}'
const bodyFormatOptions: { title: string; value: WebhookBodyFormat }[] = [
  { title: 'application/json', value: 'json' },
  { title: 'application/x-www-form-urlencoded', value: 'form' },
  { title: 'text/plain', value: 'text' },
]
const placeholders = computed(() => [
  { key: '{body.title}', hint: t('通知标题，如「任务 error.sh 执行失败（退出码 1）」。') },
  {
    key: '{body.message}',
    hint: t('通知正文：执行成功取标准输出的最后 50 行，失败取标准错误的最后 50 行；开始事件为空。'),
  },
  { key: '{body.output}', hint: t('标准输出原文（不裁剪），开始事件为空。') },
  { key: '{body.stderr}', hint: t('标准错误原文（不裁剪），开始事件为空。') },
  { key: '{body.error}', hint: t('失败原因，成功时为空。') },
  { key: '{body.scriptPath}', hint: t('本次执行实际使用的脚本路径，工作流事件为空。') },
  { key: '{body.event}', hint: 'started / succeeded / failed / test。' },
  { key: '{body.status}', hint: t('本次执行的终态，开始事件为 running。') },
  { key: '{body.exitCode}', hint: t('脚本退出码，开始事件为空。') },
  { key: '{body.startedAt}', hint: t('开始时间（RFC 3339，UTC）。') },
  { key: '{body.finishedAt}', hint: t('结束时间（RFC 3339，UTC），开始事件为 null。') },
  { key: '{body.runId}', hint: t('执行记录 ID，可用来回查控制台里的日志。') },
  { key: '{body.jobName}', hint: t('任务名称（工作流事件是 workflowName）。') },
  { key: '{body.trigger}', hint: t('schedule（定时）或 manual（手动）。') },
  { key: '{body.agentId}', hint: t('执行该任务的节点 ID。') },
  { key: '{body.workspaceId}', hint: t('工作空间名称。') },
  { key: '{body.eventId}', hint: t('runId:event，重试时不变，可用它去重。') },
  { key: '{body.sentAt}', hint: t('发送时间（RFC 3339），仅测试发送事件有。') },
])
const defaultEventOptions = computed(() => [
  { title: t('开始'), value: 'started' as NotificationEvent },
  { title: t('执行成功'), value: 'succeeded' as NotificationEvent },
  { title: t('执行失败（含超时）'), value: 'failed' as NotificationEvent },
])
function entryChannelOptions(index: number) {
  const chosen = new Set(
    defaultsDraft.value.webhooks
      .filter((other, current) => current !== index && other.webhookId)
      .map(other => other.webhookId),
  )
  const current = defaultsDraft.value.webhooks[index]?.webhookId ?? ''
  return [
    { title: t('不发送通知'), value: '' },
    ...(original.value ?? [])
      .filter(hook => !chosen.has(hook.id))
      .map(hook => ({ title: hook.name, value: hook.id })),
    ...(current && !(original.value ?? []).some(hook => hook.id === current)
      ? [{ title: t('已移除的 Webhook'), value: current }]
      : []),
  ]
}
const defaultsDirty = computed(() => JSON.stringify(defaultsDraft.value) !== JSON.stringify(originalDefaults.value))
const defaultsIncomplete = computed(() => {
  const entries = defaultsDraft.value.webhooks
  const incomplete = entries.some(entry => !entry.webhookId || !entry.events.length)
  const duplicates = entries.some(
    (entry, index) => entries.findIndex(other => other.webhookId === entry.webhookId) !== index,
  )
  return incomplete || duplicates
})
const defaultsSummary = computed(() => {
  if (!defaults.value.webhooks.length) return t('不发送通知')
  return defaults.value.webhooks.map((entry) => {
    const channel = original.value?.find(hook => hook.id === entry.webhookId)?.name ?? t('已移除的 Webhook')
    const events = entry.events.map(event => defaultEventOptions.value.find(option => option.value === event)?.title ?? event)
    return `${channel} · ${events.length ? events.join('、') : t('未选择通知事件')}`
  }).join('；')
})

function parseHeaders(raw: string): Record<string, string> {
  let parsed: unknown
  try {
    parsed = JSON.parse(raw.trim() || '{}')
  } catch {
    throw new Error(t('请求头须为有效的 JSON 对象，例如 {"Authorization":"Bearer …"}。'))
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)
    || !Object.values(parsed).every(value => typeof value === 'string')) {
    throw new Error(t('请求头须为 JSON 字符串对象，例如 {"Authorization":"Bearer …"}。'))
  }
  return parsed as Record<string, string>
}

const input = computed<WebhookInput[] | null>(() => {
  try {
    return rows.value.map(({ id, name, url, headers, enabled, body, bodyEnabled, contentType }) => ({
      id,
      name,
      url,
      enabled,
      headers: parseHeaders(headers),
      body: bodyEnabled ? body.trim() || null : null,
      contentType: bodyEnabled ? contentType : null,
    }))
  } catch {
    return null
  }
})
const hooksDirty = computed(() => input.value === null || JSON.stringify(input.value) !== JSON.stringify(
  (original.value ?? []).map(({ id, name, url, headers, enabled, body, contentType }) => ({
    id, name, url, enabled, headers, body: body ?? null, contentType: contentType ?? null,
  })),
))
const dirty = computed(() => hooksDirty.value)

function resetRows() {
  const activeRow = rows.value.find(row => row.key === activeTab.value)
  rows.value = (original.value ?? []).map(hook => {
    const body = hook.body ?? ''
    return {
      ...hook,
      key: rows.value.find(row => row.id === hook.id)?.key
        ?? rows.value.find(row => !row.id && row.name === hook.name && row.url === hook.url)?.key
        ?? nextKey++,
      headers: JSON.stringify(hook.headers ?? {}, null, 2),
      body,
      bodyEnabled: body.trim() !== '',
      contentType: hook.contentType ?? 'json',
      inUse: hook.inUse,
    }
  })
  activeTab.value = rows.value.find(row => row.id === activeRow?.id)?.key
    ?? rows.value.find(row => row.name === activeRow?.name && row.url === activeRow?.url)?.key
    ?? rows.value[0]?.key
    ?? null
  error.value = ''
}

function reset() {
  resetRows()
  if (originalDefaults.value) {
    defaults.value = cloneDefaults(originalDefaults.value)
  }
}

function cloneDefaults(value: WebhookDefaults): WebhookDefaults {
  return { webhooks: value.webhooks.map(target => ({ webhookId: target.webhookId, events: [...target.events] })) }
}

function openDefaultsDialog() {
  defaultsDraft.value = cloneDefaults(defaults.value)
  defaultsDialogOpen.value = true
}

function add() {
  const key = nextKey++
  rows.value.push({
    key, name: '', url: '', headers: '{}', body: '', bodyEnabled: false, contentType: 'json',
    enabled: true, inUse: false,
  })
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
    const body = row.bodyEnabled ? row.body.trim() || null : null
    await webhooksApi.test(url, headers, body, row.bodyEnabled ? row.contentType : null)
    emit('notify', t('测试通知已发送到 {url}，请到接收方确认收到 test 事件。', { url }))
  } catch (err) {
    emit('notify', t('测试发送失败：{message}', { message: err instanceof Error ? err.message : String(err) }), 'error')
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
    emit('notify', t('请求头须为 JSON 对象，且所有值都必须是字符串。'), 'error')
    return
  }
  saving.value = true
  try {
    if (hooksDirty.value && payload) {
      original.value = await webhooksApi.save(payload)
      resetRows()
      originalDefaults.value = await settingsApi.getWebhookDefaults()
      defaults.value = cloneDefaults(originalDefaults.value)
    }
    emit('notify', t('回调通知配置已保存。'))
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
    defaults.value = cloneDefaults(originalDefaults.value)
    defaultsDraft.value = cloneDefaults(originalDefaults.value)
    defaultsDialogOpen.value = false
    emit('notify', t('新建任务与工作流的默认通知已保存。'))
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

.webhook-placeholder-example {
  margin: 0;
  padding: 8px 12px;
  border-radius: 4px;
  background: rgba(var(--v-border-color), 0.06);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 1.5;
  white-space: pre-wrap;
}

.webhook-placeholder-example {
  margin: 0;
  padding: 8px 12px;
  border-radius: 4px;
  background: rgba(var(--v-border-color), 0.06);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 1.5;
  white-space: pre-wrap;
}

.webhook-body-input :deep(textarea) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
}
</style>
