<template>
  <div>
    <v-card-subtitle class="text-wrap">各工作空间共用。Agent 不探测或安装运行时，请先在执行环境中准备。</v-card-subtitle>
    <v-card-text>
      <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
      <v-alert v-if="saved" type="success" variant="tonal" class="mb-4" role="status">运行时配置已保存。</v-alert>
      <p v-if="!loading && !error && !rows.length" class="text-medium-emphasis">未配置运行时，任务默认使用 Shell。</p>
      <div class="d-flex align-center mb-2">
        <v-tabs v-model="activeTab" color="primary" show-arrows class="runtime-tabs flex-grow-1">
          <v-tab v-for="(row, index) in rows" :key="row.tabId" :value="row.tabId">
            {{ row.name.trim() || row.id.trim() || `新运行时 ${index + 1}` }}
          </v-tab>
        </v-tabs>
        <v-btn icon="mdi-plus" variant="tonal" class="ml-2" aria-label="添加运行时" title="添加运行时"
          :disabled="!loaded || loading || saving" @click="add" />
      </div>
      <template v-if="rows.length">
        <v-window v-model="activeTab" :touch="false">
          <v-window-item v-for="(row, index) in rows" :key="row.tabId" :value="row.tabId">
            <div class="border rounded pa-3">
              <v-row dense>
                <v-col cols="12" sm="6"><v-text-field v-model="row.id" label="标识" placeholder="python312" :readonly="row.existing" /></v-col>
                <v-col cols="12" sm="6"><v-text-field v-model="row.name" label="名称" placeholder="Python 3.12" /></v-col>
                <v-col cols="12"><v-text-field v-model="row.program" label="可执行文件" placeholder="python3 或 /opt/python/bin/python3" /></v-col>
                <v-col cols="12" sm="6"><v-textarea v-model="row.args" label="默认参数" placeholder="-u" rows="2" auto-grow
                  hint="参数用空格分隔，含空格的参数请加引号。" persistent-hint /></v-col>
                <v-col cols="12" sm="6"><v-textarea v-model="row.env" label="环境变量（.env 格式）"
                  :placeholder="'APP_ENV=production\nLOG_LEVEL=info'" hint="每行一个 NAME=value，支持引号和注释。" persistent-hint rows="2" auto-grow /></v-col>
              </v-row>
              <v-btn variant="text" color="error" :disabled="saving" @click="remove(index)">移除此运行时</v-btn>
            </div>
          </v-window-item>
        </v-window>
      </template>
      <p class="text-caption text-medium-emphasis">请勿填写密钥。移除运行时并保存后，仍引用它的任务将执行失败，直至重新选择运行时。</p>
    </v-card-text>
    <v-card-actions class="flex-wrap px-4 pb-4">
      <v-btn v-if="!loaded && !loading" variant="text" @click="load">重新加载</v-btn>
      <v-spacer />
      <v-btn color="primary" variant="flat" :disabled="!loaded || loading" :loading="saving" @click="save">保存运行时</v-btn>
    </v-card-actions>
  </div>
</template>

<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { executionRuntimesApi } from '@/api/executionRuntimes'
import type { ExecutionRuntime } from '@/types'
import { formatArgs, formatEnv, parseArgs, parseEnv } from '@/utils/executionOptions'

interface RuntimeDraft {
  tabId: number
  id: string
  name: string
  program: string
  args: string
  env: string
  existing: boolean
}

const rows = ref<RuntimeDraft[]>([])
const activeTab = ref<number | null>(null)
let nextTabId = 1
const loading = ref(false)
const loaded = ref(false)
const saving = ref(false)
const saved = ref(false)
const error = ref('')

function setRows(runtimes: ExecutionRuntime[]) {
  const previous = rows.value
  rows.value = runtimes.map(runtime => ({
    ...runtime,
    tabId: previous.find(row => row.id === runtime.id)?.tabId ?? nextTabId++,
    args: formatArgs(runtime.args), env: formatEnv(runtime.env), existing: true,
  }))
  if (!rows.value.some(row => row.tabId === activeTab.value)) activeTab.value = rows.value[0]?.tabId ?? null
}

function add() {
  const tabId = nextTabId++
  rows.value.push({ tabId, id: '', name: '', program: '', args: '', env: '', existing: false })
  activeTab.value = tabId
}

function remove(index: number) {
  const wasActive = rows.value[index]?.tabId === activeTab.value
  rows.value.splice(index, 1)
  if (wasActive) activeTab.value = rows.value[Math.min(index, rows.value.length - 1)]?.tabId ?? null
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    setRows(await executionRuntimesApi.list())
    loaded.value = true
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

async function save() {
  if (!loaded.value || saving.value) return
  saving.value = true
  saved.value = false
  error.value = ''
  try {
    const activeId = rows.value.find(row => row.tabId === activeTab.value)?.id
    const runtimes = rows.value.map(({ id, name, program, args, env }) => ({
      id: id.trim(), name, program, args: parseArgs(args), env: parseEnv(env),
    }))
    setRows(await executionRuntimesApi.save(runtimes))
    activeTab.value = rows.value.find(row => row.id === activeId)?.tabId ?? rows.value[0]?.tabId ?? null
    saved.value = true
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}

onMounted(load)
</script>

<style scoped>
.runtime-tabs {
  min-width: 0;
}
</style>
