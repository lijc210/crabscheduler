<template>
  <div class="px-4 pb-4">
    <p class="text-body-2 text-medium-emphasis mb-4">
      自动备份保存在服务端私有目录。任务与工作流按工作空间分别保存；参数配置和用户为全局数据。
    </p>
    <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
    <v-alert v-if="notice" type="success" variant="tonal" class="mb-4" role="status">{{ notice }}</v-alert>

    <v-card variant="outlined" class="mb-4">
      <v-card-title class="text-subtitle-1">定期备份</v-card-title>
      <v-card-text>
        <v-switch v-model="policy.enabled" label="启用自动备份" color="primary" hide-details class="mb-3" />
        <v-row>
          <v-col cols="12" sm="6">
            <v-text-field v-model.number="policy.intervalHours" label="备份间隔" type="number" min="1" max="8760" suffix="小时" />
          </v-col>
          <v-col cols="12" sm="6">
            <v-text-field v-model.number="policy.keepCount" label="每类保留份数" type="number" min="1" max="100" suffix="份"
              hint="保存时会清理超过保留数的旧备份。" persistent-hint />
          </v-col>
        </v-row>
        <div class="text-caption text-medium-emphasis">
          上次备份：{{ policy.lastBackupAt ? new Date(policy.lastBackupAt).toLocaleString() : '尚未执行' }}
        </div>
      </v-card-text>
      <v-card-actions class="px-4 pb-4">
        <v-spacer />
        <v-btn color="primary" variant="flat" :loading="savingPolicy" @click="savePolicy">保存备份策略</v-btn>
      </v-card-actions>
    </v-card>

    <v-card variant="outlined">
      <v-card-title class="text-subtitle-1">分类备份</v-card-title>
      <v-list lines="two" class="bg-transparent">
        <v-list-item v-for="kind in kinds" :key="kind.value" :title="kind.label" :subtitle="kind.description">
          <template #append>
            <div class="d-flex flex-wrap justify-end ga-2">
              <v-btn size="small" variant="tonal" prepend-icon="mdi-download" :loading="busy === kind.value" @click="exportKind(kind.value)">
                导出 YAML
              </v-btn>
              <v-btn size="small" variant="tonal" prepend-icon="mdi-upload" @click="openImport(kind.value)">
                导入 YAML
              </v-btn>
              <v-menu v-if="lists[kind.value]?.length">
                <template #activator="{ props }">
                  <v-btn size="small" variant="text" v-bind="props">历史（{{ lists[kind.value].length }}）</v-btn>
                </template>
                <v-list density="compact" max-height="360">
                  <v-list-item v-for="entry in lists[kind.value]" :key="entry.id"
                    :title="new Date(entry.createdAt).toLocaleString()" :subtitle="formatSize(entry.sizeBytes)"
                    prepend-icon="mdi-download" @click="downloadEntry(kind.value, entry)" />
                </v-list>
              </v-menu>
              <v-btn size="small" variant="text" icon="mdi-refresh" :aria-label="`刷新${kind.label}备份列表`" @click="loadList(kind.value)" />
            </div>
          </template>
          <template #subtitle>
            <span>{{ kind.description }}</span>
            <span v-if="lists[kind.value]?.length" class="d-block mt-1">
              最近备份：{{ new Date(lists[kind.value][0].createdAt).toLocaleString() }} · {{ formatSize(lists[kind.value][0].sizeBytes) }}
            </span>
            <span v-else class="d-block mt-1">暂无备份</span>
          </template>
        </v-list-item>
      </v-list>
      <v-card-actions class="px-4 pb-4">
        <v-btn variant="text" :loading="busy === 'all'" @click="createAll">立即备份全部类型</v-btn>
        <v-spacer />
        <span class="text-caption text-medium-emphasis">文件包含配置数据，请妥善保管。</span>
      </v-card-actions>
    </v-card>

    <input ref="fileInput" class="d-none" type="file" accept=".yaml,.yml,application/yaml,text/yaml,text/plain" @change="readImportFile">
    <v-dialog v-model="importOpen" max-width="640" :persistent="restoring">
      <v-card>
        <v-card-title class="pt-5 px-6">导入{{ activeKindLabel }} YAML</v-card-title>
        <v-card-text class="px-6">
          <div v-if="fileName" class="text-body-2 mb-3">文件：{{ fileName }}</div>
          <v-alert v-if="importError" type="error" variant="tonal" density="compact" class="mb-3">{{ importError }}</v-alert>
          <template v-if="documentValue">
            <v-select v-if="needsWorkspaces" v-model="selectedWorkspaces" :items="availableWorkspaces" label="选择要恢复的工作空间" multiple chips />
            <v-radio-group v-if="activeKind !== 'settings'" v-model="mode" label="冲突处理方式" inline>
              <v-radio value="merge" label="合并：保留目标中已存在的同 ID 项" />
              <v-radio value="overwrite" label="覆盖：用文件内容更新同 ID 项" />
            </v-radio-group>
            <v-alert v-if="activeKind === 'users'" type="warning" variant="tonal" density="compact" class="mb-3">
              用户备份不含密码哈希。恢复的用户将处于停用状态，必须先重置密码再启用。
            </v-alert>
            <v-alert v-else-if="activeKind === 'settings'" type="warning" variant="tonal" density="compact" class="mb-3">
              参数配置为全局设置，导入后立即生效。该文件可能包含运行时环境变量、Webhook 地址和请求头等敏感信息。
            </v-alert>
            <v-alert v-else type="warning" variant="tonal" density="compact" class="mb-3">
              覆盖可能立即改变任务调度。运行中或排队中的任务/工作流无法覆盖；任务环境变量不会从 YAML 恢复。
            </v-alert>
            <div v-if="progress" class="text-caption text-medium-emphasis">{{ progress }}</div>
          </template>
        </v-card-text>
        <v-card-actions class="px-6 pb-5">
          <v-spacer />
          <v-btn variant="text" :disabled="restoring" @click="importOpen = false">取消</v-btn>
          <v-btn v-if="documentValue" color="primary" :loading="restoring" :disabled="needsWorkspaces && !selectedWorkspaces.length" @click="restore">
            确认导入
          </v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { parse } from 'yaml'

import { backupsApi, type BackupEntry, type BackupKind, type BackupPolicy, type RestoreMode } from '@/api/backups'
import { globalApi } from '@/api/client'
import { executionRuntimesApi } from '@/api/executionRuntimes'
import { settingsApi } from '@/api/settings'
import { webhooksApi } from '@/api/webhooks'
import type { AgentHeartbeatPolicy, LogCapturePolicy, RetentionPolicy, RuntimeSettings, WorkspaceCatalog } from '@/types'

const kinds: { value: BackupKind; label: string; description: string }[] = [
  { value: 'tasks', label: '任务', description: '独立任务定义，按工作空间分组；不包含任务环境变量。' },
  { value: 'workflows', label: '工作流', description: '工作流与其步骤任务，按工作空间分组。' },
  { value: 'settings', label: '参数配置', description: '全局心跳、日志、保留、运行时与 Webhook 配置。' },
  { value: 'users', label: '用户', description: '全局用户、权限与空间授权，不含密码。' },
]
const policy = reactive<BackupPolicy>({ enabled: true, intervalHours: 24, keepCount: 10, lastBackupAt: null })
const lists = reactive<Record<BackupKind, BackupEntry[]>>({ tasks: [], workflows: [], settings: [], users: [] })
const availableWorkspaces = ref<string[]>([])
const error = ref('')
const notice = ref('')
const savingPolicy = ref(false)
const busy = ref<BackupKind | 'all' | ''>('')
const fileInput = ref<HTMLInputElement | null>(null)
const activeKind = ref<BackupKind>('tasks')
const fileName = ref('')
const importOpen = ref(false)
const importError = ref('')
const documentValue = ref<Record<string, unknown> | null>(null)
const selectedWorkspaces = ref<string[]>([])
const mode = ref<RestoreMode>('merge')
const restoring = ref(false)
const progress = ref('')
const activeKindLabel = computed(() => kinds.find(kind => kind.value === activeKind.value)?.label ?? '')
const needsWorkspaces = computed(() => activeKind.value === 'tasks' || activeKind.value === 'workflows')

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function formatSize(size: number) {
  return size < 1024 ? `${size} B` : `${(size / 1024).toFixed(1)} KiB`
}

function saveFile(name: string, content: string) {
  const url = URL.createObjectURL(new Blob([content], { type: 'application/yaml;charset=utf-8' }))
  const link = document.createElement('a')
  link.href = url
  link.download = name
  document.body.append(link)
  link.click()
  link.remove()
  window.setTimeout(() => URL.revokeObjectURL(url), 0)
}

async function loadList(kind: BackupKind) {
  try {
    lists[kind] = await backupsApi.list(kind)
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
  }
}

async function load() {
  error.value = ''
  try {
    const [savedPolicy, catalog] = await Promise.all([
      backupsApi.policy(),
      globalApi.get<WorkspaceCatalog>('/workspaces'),
    ])
    Object.assign(policy, savedPolicy)
    availableWorkspaces.value = catalog.ids
    await Promise.all(kinds.map(kind => loadList(kind.value)))
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
  }
}

async function savePolicy() {
  if (!Number.isInteger(policy.intervalHours) || policy.intervalHours < 1 || policy.intervalHours > 8760
    || !Number.isInteger(policy.keepCount) || policy.keepCount < 1 || policy.keepCount > 100) {
    error.value = '备份间隔须为 1–8760 小时，保留份数须为 1–100。'
    return
  }
  savingPolicy.value = true
  error.value = ''
  notice.value = ''
  try {
    Object.assign(policy, await backupsApi.savePolicy(policy))
    notice.value = '备份策略已保存。'
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
  } finally {
    savingPolicy.value = false
  }
}

async function exportKind(kind: BackupKind) {
  busy.value = kind
  error.value = ''
  try {
    const entry = await backupsApi.create(kind)
    const file = await backupsApi.read(kind, entry.id)
    saveFile(file.fileName, file.content)
    await loadList(kind)
    notice.value = `已导出${kinds.find(item => item.value === kind)?.label} YAML。`
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
  } finally {
    busy.value = ''
  }
}

async function downloadEntry(kind: BackupKind, entry: BackupEntry) {
  try {
    const file = await backupsApi.read(kind, entry.id)
    saveFile(file.fileName, file.content)
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
  }
}

async function createAll() {
  busy.value = 'all'
  error.value = ''
  try {
    const entries = await Promise.all(kinds.map(kind => backupsApi.create(kind.value)))
    for (const kind of kinds) await loadList(kind.value)
    notice.value = `已生成 ${entries.length} 类备份。可在各类型的“导出 YAML”中下载文件。`
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
  } finally {
    busy.value = ''
  }
}

function openImport(kind: BackupKind) {
  activeKind.value = kind
  fileName.value = ''
  importError.value = ''
  documentValue.value = null
  selectedWorkspaces.value = []
  mode.value = 'merge'
  progress.value = ''
  if (fileInput.value) {
    fileInput.value.value = ''
    fileInput.value.click()
  }
}

async function readImportFile(event: Event) {
  const file = (event.target as HTMLInputElement).files?.[0]
  if (!file) return
  importOpen.value = true
  fileName.value = file.name
  importError.value = ''
  documentValue.value = null
  try {
    if (file.size > 16 * 1024 * 1024) throw new Error('YAML 文件不能超过 16 MiB。')
    const value: unknown = parse(await file.text(), { maxAliasCount: 50 })
    if (!record(value)) throw new Error('YAML 顶层必须是对象。')
    if (value.apiVersion !== 'crabscheduler.io/backup/v1' || value.kind !== activeKind.value) {
      throw new Error('YAML 的 apiVersion 或 kind 与所选类型不符。')
    }
    if (needsWorkspaces.value) {
      if (!Array.isArray(value.workspaces)) throw new Error('YAML 缺少 workspaces 数组。')
      const sourceIds = value.workspaces.flatMap(space => record(space) && typeof space.id === 'string' ? [space.id] : [])
      selectedWorkspaces.value = availableWorkspaces.value.filter(id => sourceIds.includes(id))
      if (!selectedWorkspaces.value.length) throw new Error('文件中没有与当前服务器匹配的工作空间。')
    }
    documentValue.value = value
  } catch (cause) {
    importError.value = cause instanceof Error ? cause.message : String(cause)
  }
}

async function importSettings(document: Record<string, unknown>) {
  const data = document.data
  if (!record(data) || !record(data.runtimeSettings) || !Array.isArray(data.executionRuntimes) || !Array.isArray(data.webhooks)) {
    throw new Error('参数配置 YAML 缺少 runtimeSettings、executionRuntimes 或 webhooks。')
  }
  const settings = data.runtimeSettings as unknown as RuntimeSettings
  await settingsApi.save(settings.agentHeartbeat as AgentHeartbeatPolicy)
  await settingsApi.saveLogCapture(settings.logCapture as LogCapturePolicy)
  await settingsApi.saveRetention(settings.retention as RetentionPolicy)
  await executionRuntimesApi.save(data.executionRuntimes as Awaited<ReturnType<typeof executionRuntimesApi.list>>)
  await webhooksApi.save(data.webhooks as Awaited<ReturnType<typeof webhooksApi.list>>)
}

async function restore() {
  const value = documentValue.value
  if (!value || restoring.value) return
  restoring.value = true
  importError.value = ''
  progress.value = '正在校验并恢复配置…'
  try {
    if (activeKind.value === 'settings') {
      await importSettings(value)
      notice.value = '全局参数配置已恢复。'
    } else {
      const result = await backupsApi.restore(activeKind.value, value, selectedWorkspaces.value, mode.value)
      notice.value = `导入完成：更新或新增 ${result.imported} 项，跳过 ${result.skipped} 项。${result.warnings.join(' ')}`
    }
    importOpen.value = false
    progress.value = ''
    await loadList(activeKind.value)
  } catch (cause) {
    importError.value = cause instanceof Error ? cause.message : String(cause)
    progress.value = ''
  } finally {
    restoring.value = false
  }
}

onMounted(load)
</script>

<style scoped>
.backup-manager {
  max-width: 980px;
}
</style>
