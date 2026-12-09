<template>
  <div class="settings-card-content">
    <v-card-subtitle class="text-wrap">{{ $t('各工作空间共用。Agent 不探测或安装运行时，请先在执行环境中准备。') }}</v-card-subtitle>
      <v-card-text>
        <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
        <v-alert v-if="!loading && !error && !rows.length" type="warning" variant="tonal" class="mb-4" role="alert">
          {{ $t('还没有执行运行时，任务与工作流步骤都无法运行；请先添加一个，例如用 sh 加 -c 运行 shell 脚本。') }}
        </v-alert>
      <div class="d-flex align-center mb-2">
        <v-tabs v-model="activeTab" color="primary" show-arrows class="runtime-tabs flex-grow-1">
          <v-tab v-for="(row, index) in rows" :key="row.tabId" :value="row.tabId">
            {{ row.name.trim() || row.id.trim() || $t('新运行时') + (index + 1) }}
          </v-tab>
        </v-tabs>
        <v-btn icon="mdi-plus" variant="tonal" class="ml-2" :aria-label="$t('添加运行时')" :title="$t('添加运行时')"
          :disabled="!loaded || loading || saving" @click="add" />
      </div>
      <template v-if="rows.length">
        <v-window v-model="activeTab" :touch="false">
          <v-window-item v-for="(row, index) in rows" :key="row.tabId" :value="row.tabId">
            <div class="border rounded pa-3">
              <div class="settings-field-grid runtime-fields">
                <v-text-field v-model="row.id" :label="$t('标识')" placeholder="python312" active
                  variant="outlined" density="comfortable" color="primary" :readonly="row.existing" />
                <v-text-field v-model="row.name" :label="$t('名称')" placeholder="Python 3.12" active
                  variant="outlined" density="comfortable" color="primary" />
                <v-text-field v-model="row.program" :label="$t('可执行文件')" :placeholder="$t('python3 或 /opt/python/bin/python3')"
                  class="settings-field-full" active variant="outlined" density="comfortable" color="primary" />
                <v-text-field v-model="row.args" :label="$t('默认参数')" placeholder="-u" class="settings-field-full" active
                  variant="outlined" density="comfortable" color="primary"
                  :hint="$t('用空格分隔参数；含空格时加引号。')" persistent-hint />
                <v-textarea v-model="row.env" :label="$t('环境变量（.env 格式）')" placeholder="APP_ENV=production"
                  class="settings-field-full" active variant="outlined" density="comfortable" color="primary"
                  :hint="$t('每行填写一个 NAME=value。')" persistent-hint rows="3" />
              </div>
                <v-btn variant="text" color="error" :disabled="saving || row.inUse" @click="remove(index)">{{ $t('移除此运行时') }}</v-btn>
                <div v-if="row.inUse" class="text-caption text-medium-emphasis">{{ $t('正被任务或工作流使用，先解除引用后才能移除。') }}</div>
            </div>
          </v-window-item>
        </v-window>
      </template>
      <p class="text-caption text-medium-emphasis">{{ $t('请勿填写密钥。任务或工作流仍引用运行时时，必须先解除引用才能移除。') }}</p>
    </v-card-text>
    <v-card-actions class="settings-actions">
      <v-btn variant="text" :disabled="!dirty || saving" @click="reset">{{ $t('撤销未保存修改') }}</v-btn>
      <v-btn v-if="!loaded && !loading" variant="text" @click="load">{{ $t('重新加载') }}</v-btn>
      <v-spacer />
      <v-btn color="primary" variant="flat" :disabled="!loaded || loading || saving || !dirty"
        :loading="saving" @click="save">{{ $t('保存运行时') }}</v-btn>
    </v-card-actions>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { executionRuntimesApi } from '@/api/executionRuntimes'
import type { RuntimeSettingsEntry } from '@/api/executionRuntimes'
import type { ExecutionRuntime } from '@/types'
import { formatArgs, formatEnv, parseArgs, parseEnv } from '@/utils/executionOptions'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const emit = defineEmits<{ notify: [message: string, color?: 'success' | 'error'] }>()

interface RuntimeDraft {
  tabId: number
  id: string
  name: string
  program: string
  args: string
  env: string
  existing: boolean
  inUse: boolean
}

const rows = ref<RuntimeDraft[]>([])
const activeTab = ref<number | null>(null)
let nextTabId = 1
const loading = ref(false)
const loaded = ref(false)
const saving = ref(false)
const error = ref('')
const originalValue = ref('')
const originalRuntimes = ref<RuntimeSettingsEntry[]>([])

function snapshot(): string {
  return JSON.stringify(rows.value.map(({ id, name, program, args, env }) => ({
    id: id.trim(), name, program, args, env,
  })))
}

const dirty = computed(() => loaded.value && originalValue.value !== snapshot())

function setRows(runtimes: RuntimeSettingsEntry[]) {
  const previous = rows.value
  rows.value = runtimes.map(runtime => ({
    ...runtime,
    tabId: previous.find(row => row.id === runtime.id)?.tabId ?? nextTabId++,
    args: formatArgs(runtime.args), env: formatEnv(runtime.env), existing: true, inUse: runtime.inUse,
  }))
  if (!rows.value.some(row => row.tabId === activeTab.value)) activeTab.value = rows.value[0]?.tabId ?? null
}

function add() {
  const tabId = nextTabId++
  rows.value.push({ tabId, id: '', name: '', program: '', args: '', env: '', existing: false, inUse: false })
  activeTab.value = tabId
}

function remove(index: number) {
  const wasActive = rows.value[index]?.tabId === activeTab.value
  rows.value.splice(index, 1)
  if (wasActive) activeTab.value = rows.value[Math.min(index, rows.value.length - 1)]?.tabId ?? null
}

function reset() {
  if (!loaded.value) return
  const activeId = rows.value.find(row => row.tabId === activeTab.value)?.id
  setRows(originalRuntimes.value)
  activeTab.value = rows.value.find(row => row.id === activeId)?.tabId ?? rows.value[0]?.tabId ?? null
  originalValue.value = snapshot()
  error.value = ''
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    originalRuntimes.value = await executionRuntimesApi.list()
    setRows(originalRuntimes.value)
    originalValue.value = snapshot()
    loaded.value = true
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

async function save() {
  if (!loaded.value || !dirty.value || saving.value) return
  saving.value = true
  error.value = ''
  try {
    const activeId = rows.value.find(row => row.tabId === activeTab.value)?.id
    const runtimes = rows.value.map(({ id, name, program, args, env }) => ({
      id: id.trim(), name, program, args: parseArgs(args), env: parseEnv(env),
    }))
    originalRuntimes.value = await executionRuntimesApi.save(runtimes)
    setRows(originalRuntimes.value)
    activeTab.value = rows.value.find(row => row.id === activeId)?.tabId ?? rows.value[0]?.tabId ?? null
    originalValue.value = snapshot()
    emit('notify', t('运行时配置已保存。'))
  } catch (err) {
    emit('notify', err instanceof Error ? err.message : String(err), 'error')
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
