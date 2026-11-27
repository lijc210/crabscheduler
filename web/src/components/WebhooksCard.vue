<template>
  <div class="px-4 pb-4">
    <p class="text-body-2 text-medium-emphasis mb-4">各工作空间共用。任务可选择一个 Webhook 和要通知的事件。服务端向公网 HTTP(S) 地址发送 JSON POST。</p>
    <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
    <v-alert v-if="saved" type="success" variant="tonal" class="mb-4" role="status">回调通知配置已保存。</v-alert>
    <v-progress-linear v-if="loading" indeterminate />
    <v-btn v-else-if="!original" variant="tonal" @click="load">重试</v-btn>
    <v-form v-else @submit.prevent="save">
      <p v-if="!rows.length" class="text-body-2 text-medium-emphasis mb-3">尚未配置 Webhook。</p>
      <div v-for="(row, index) in rows" :key="row.key" class="border rounded pa-3 mb-3">
        <v-text-field v-model="row.name" label="名称" maxlength="100" :disabled="saving" required />
        <v-text-field v-model="row.url" label="回调地址" placeholder="https://example.com/webhook"
          type="url" autocomplete="off" maxlength="4096" :disabled="saving" required />
        <v-textarea v-model="row.headers" label="自定义请求头（JSON 对象）" :placeholder="headersPlaceholder"
          hint='默认 {}。值须为字符串，例如 {"Authorization":"Bearer …","X-API-Key":"…"}。'
          persistent-hint rows="3" auto-grow :disabled="saving" />
        <v-btn color="error" variant="text" :disabled="saving" @click="rows.splice(index, 1)">移除 Webhook</v-btn>
      </div>
      <div class="d-flex flex-wrap align-center ga-2">
        <v-btn variant="tonal" :disabled="saving || rows.length >= 50" @click="add">添加 Webhook</v-btn>
        <v-spacer />
        <v-btn variant="text" :disabled="!dirty || saving" @click="reset">撤销未保存修改</v-btn>
        <v-btn type="submit" color="primary" variant="flat" :disabled="!dirty || saving" :loading="saving">保存回调配置</v-btn>
      </div>
    </v-form>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { webhooksApi, type WebhookInput } from '@/api/webhooks'
import type { Webhook } from '@/types'

interface WebhookDraft {
  key: number
  id?: string
  name: string
  url: string
  headers: string
}

const original = ref<Webhook[]>()
const rows = ref<WebhookDraft[]>([])
const loading = ref(false)
const saving = ref(false)
const saved = ref(false)
const error = ref('')
let nextKey = 0
const headersPlaceholder = '{\n  "Authorization": "Bearer …"\n}'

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
    return rows.value.map(({ id, name, url, headers }) => ({ id, name, url, headers: parseHeaders(headers) }))
  } catch {
    return null
  }
})
const dirty = computed(() => input.value === null || JSON.stringify(input.value) !== JSON.stringify(original.value))

function reset() {
  rows.value = (original.value ?? []).map(hook => ({
    ...hook,
    key: nextKey++,
    headers: JSON.stringify(hook.headers ?? {}, null, 2),
  }))
  error.value = ''
  saved.value = false
}

function add() {
  saved.value = false
  rows.value.push({ key: nextKey++, name: '', url: '', headers: '{}' })
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    original.value = await webhooksApi.list()
    reset()
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

async function save() {
  const payload = input.value
  if (!payload) {
    error.value = '请求头须为 JSON 对象，且所有值都必须是字符串。'
    return
  }
  saving.value = true
  error.value = ''
  saved.value = false
  try {
    original.value = await webhooksApi.save(payload)
    reset()
    saved.value = true
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}

onMounted(load)
</script>
