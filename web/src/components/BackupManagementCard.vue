<template>
  <div class="settings-card-content">
    <v-card-text class="px-5 pt-2 pb-3">
      <p class="text-body-2 text-medium-emphasis mb-4">
        自动备份和立即备份均保存在服务端私有目录；也可以导出 YAML 文件，或从文件、服务端备份恢复。
      </p>
      <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>

      <v-switch v-model="policy.enabled" label="启用自动备份" color="primary" hide-details class="mb-3" />
      <div class="settings-field-grid">
        <v-text-field v-model.number="policy.intervalHours" label="备份间隔" type="number" min="1" max="8760" suffix="小时" />
        <v-text-field v-model.number="policy.keepCount" label="每类保留份数" type="number" min="1" max="100" suffix="份"
          hint="保存时会清理超过保留数的旧备份。" persistent-hint />
      </div>
      <div class="text-caption text-medium-emphasis">
        上次备份：{{ policy.lastBackupAt ? new Date(policy.lastBackupAt).toLocaleString() : '尚未执行' }}
      </div>
      <div class="d-flex flex-wrap align-center ga-2 mt-4">
        <v-btn color="primary" variant="flat" prepend-icon="mdi-content-save-plus" :loading="busy" @click="createAll">
          立即备份
        </v-btn>
        <v-btn variant="tonal" prepend-icon="mdi-download" :disabled="busy || restoring" @click="exportBundle">
          导出 YAML
        </v-btn>
        <v-btn variant="tonal" prepend-icon="mdi-file-upload-outline" :disabled="busy || restoring" @click="openFileImport">
          从文件恢复
        </v-btn>
        <v-btn variant="tonal" prepend-icon="mdi-backup-restore" :disabled="busy || restoring" @click="openBackupImport">
          从备份恢复
        </v-btn>
      </div>
    </v-card-text>
    <v-card-actions class="settings-actions flex-wrap">
      <v-btn variant="text" :disabled="savingPolicy || policyUsesDefaults" @click="fillPolicyDefaults">
        填入默认值
      </v-btn>
      <v-btn variant="text" :disabled="!policyDirty || savingPolicy" @click="resetPolicy">
        撤销未保存修改
      </v-btn>
      <v-spacer />
      <v-btn color="primary" variant="flat" :disabled="!policyDirty || savingPolicy" :loading="savingPolicy" @click="savePolicy">
        保存备份策略
      </v-btn>
    </v-card-actions>

    <input ref="fileInput" class="d-none" type="file" accept=".yaml,.yml,application/yaml,text/yaml,text/plain" @change="readImportFile">
    <v-dialog v-model="backupImportOpen" max-width="560" :persistent="restoring">
      <v-card>
        <v-card-title class="pt-5 px-6">从服务端备份恢复</v-card-title>
        <v-card-text class="px-6">
          <v-alert v-if="backupImportError" type="error" variant="tonal" density="compact" class="mb-3">
            {{ backupImportError }}
          </v-alert>
          <v-select v-model="selectedBackupKind" :items="kinds" item-title="label" item-value="value"
            label="备份分类" :disabled="loadingBackups || restoring" @update:model-value="selectedBackupId = ''" />
          <v-select v-model="selectedBackupId" :items="selectedBackupOptions" label="选择备份"
            :loading="loadingBackups" :disabled="loadingBackups || restoring || !selectedBackupOptions.length"
            no-data-text="此分类暂无服务端备份" />
          <p v-if="selectedBackup" class="text-caption text-medium-emphasis">
            {{ formatBytes(selectedBackup.sizeBytes) }}
          </p>
        </v-card-text>
        <v-card-actions class="px-6 pb-5">
          <v-spacer />
          <v-btn variant="text" :disabled="restoring" @click="backupImportOpen = false">取消</v-btn>
          <v-btn color="primary" :loading="restoring" :disabled="!selectedBackupId || loadingBackups"
            @click="readServerBackup">继续</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
    <v-dialog v-model="importOpen" max-width="640" :persistent="restoring">
      <v-card>
        <v-card-title class="pt-5 px-6">恢复备份</v-card-title>
        <v-card-text class="px-6">
          <div v-if="fileName" class="text-body-2 mb-3">文件：{{ fileName }}</div>
          <v-alert v-if="importError" type="error" variant="tonal" density="compact" class="mb-3">{{ importError }}</v-alert>
          <template v-if="documentValue">
            <div class="text-subtitle-2 mb-2">选择要恢复的分类</div>
            <v-row dense class="mb-2">
              <v-col v-for="kind in availableKinds" :key="kind.value" cols="6" sm="3">
                <v-checkbox v-model="selectedKinds" :value="kind.value" :label="kind.label" density="compact" hide-details />
              </v-col>
            </v-row>
            <v-select v-if="needsWorkspaces" v-model="selectedWorkspaces" :items="restoreWorkspaces"
              label="选择要恢复的工作空间" multiple chips />
            <v-radio-group v-if="needsConflictMode" v-model="mode" label="冲突处理方式" inline>
              <v-radio value="merge" label="合并：保留目标中已存在的同 ID 项" />
              <v-radio value="overwrite" label="覆盖：用文件内容更新同 ID 项" />
            </v-radio-group>
            <v-alert v-if="selectedKinds.includes('users')" type="warning" variant="tonal" density="compact" class="mb-3">
              用户备份不含密码哈希。恢复的用户将处于停用状态，必须先重置密码再启用。
            </v-alert>
            <v-alert v-if="selectedKinds.includes('settings')" type="warning" variant="tonal" density="compact" class="mb-3">
              参数配置为全局设置，导入后立即生效。该文件可能包含运行时环境变量、Webhook 地址和请求头等敏感信息。
            </v-alert>
            <v-alert v-if="selectedKinds.includes('tasks') || selectedKinds.includes('workflows')" type="warning" variant="tonal" density="compact" class="mb-3">
              覆盖可能立即改变任务调度。运行中或排队中的任务/工作流无法覆盖；任务环境变量不会从 YAML 恢复。
            </v-alert>
            <div v-if="progress" class="text-caption text-medium-emphasis">{{ progress }}</div>
          </template>
        </v-card-text>
        <v-card-actions class="px-6 pb-5">
          <v-spacer />
          <v-btn variant="text" :disabled="restoring" @click="importOpen = false">取消</v-btn>
          <v-btn v-if="documentValue" color="primary" :loading="restoring"
            :disabled="!selectedKinds.length || (needsWorkspaces && !selectedWorkspaces.length)" @click="restore">
            恢复所选分类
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
import type { AgentHeartbeatPolicy, LogCapturePolicy, RetentionPolicy, RuntimeSettings, WebhookDefaults, WorkspaceCatalog } from '@/types'

const emit = defineEmits<{ notify: [message: string, color?: 'success' | 'error'] }>()

const kinds: { value: BackupKind; label: string }[] = [
  { value: 'tasks', label: '任务' },
  { value: 'workflows', label: '工作流' },
  { value: 'settings', label: '参数配置' },
  { value: 'users', label: '用户' },
]
const policy = reactive<BackupPolicy>({ enabled: true, intervalHours: 24, keepCount: 10, lastBackupAt: null })
const originalPolicy = ref<{ enabled: boolean; intervalHours: number; keepCount: number } | null>(null)
const availableWorkspaces = ref<string[]>([])
const backupEntries = reactive<Record<BackupKind, BackupEntry[]>>({ tasks: [], workflows: [], settings: [], users: [] })
const error = ref('')
const savingPolicy = ref(false)
const busy = ref(false)
const loadingBackups = ref(false)
const fileInput = ref<HTMLInputElement | null>(null)
const fileName = ref('')
const importOpen = ref(false)
const importError = ref('')
const documentValue = ref<Record<string, unknown> | null>(null)
const backupImportOpen = ref(false)
const backupImportError = ref('')
const selectedBackupKind = ref<BackupKind>('tasks')
const selectedBackupId = ref('')
const selectedKinds = ref<BackupKind[]>([])
const selectedWorkspaces = ref<string[]>([])
const mode = ref<RestoreMode>('merge')
const restoring = ref(false)
const progress = ref('')
const policyUsesDefaults = computed(() => policy.intervalHours === 24 && policy.keepCount === 10)
const policyDirty = computed(() => originalPolicy.value !== null
  && (policy.enabled !== originalPolicy.value.enabled
    || policy.intervalHours !== originalPolicy.value.intervalHours
    || policy.keepCount !== originalPolicy.value.keepCount))
const bundleCategories = computed(() => record(documentValue.value?.categories) ? documentValue.value.categories : {})
const availableKinds = computed(() => kinds.filter(kind => Object.hasOwn(bundleCategories.value, kind.value)))
const selectedBackupOptions = computed(() => backupEntries[selectedBackupKind.value].map(entry => ({
  title: `${new Date(entry.createdAt).toLocaleString()} · ${entry.fileName}`,
  value: entry.id,
})))
const selectedBackup = computed(() => backupEntries[selectedBackupKind.value]
  .find(entry => entry.id === selectedBackupId.value))
const needsWorkspaces = computed(() => selectedKinds.value.some(kind => kind === 'tasks' || kind === 'workflows'))
const needsConflictMode = computed(() => selectedKinds.value.some(kind => kind !== 'settings'))
const restoreWorkspaces = computed(() => {
  const sourceIds = new Set<string>()
  for (const kind of ['tasks', 'workflows'] as const) {
    const document = bundleCategories.value[kind]
    if (!selectedKinds.value.includes(kind) || !record(document) || !Array.isArray(document.workspaces)) continue
    for (const space of document.workspaces) {
      if (record(space) && typeof space.id === 'string' && availableWorkspaces.value.includes(space.id)) {
        sourceIds.add(space.id)
      }
    }
  }
  return Array.from(sourceIds).sort()
})

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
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

async function load() {
  error.value = ''
  try {
    const [savedPolicy, catalog] = await Promise.all([
      backupsApi.policy(),
      globalApi.get<WorkspaceCatalog>('/workspaces'),
    ])
    Object.assign(policy, savedPolicy)
    originalPolicy.value = {
      enabled: policy.enabled,
      intervalHours: policy.intervalHours,
      keepCount: policy.keepCount,
    }
    availableWorkspaces.value = catalog.ids
    await refreshBackupEntries()
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
  }
}

async function refreshBackupEntries() {
  loadingBackups.value = true
  try {
    const entries = await Promise.all(kinds.map(kind => backupsApi.list(kind.value)))
    kinds.forEach((kind, index) => { backupEntries[kind.value] = entries[index] })
  } finally {
    loadingBackups.value = false
  }
}

async function savePolicy() {
  if (!policyDirty.value || savingPolicy.value) return
  if (!Number.isInteger(policy.intervalHours) || policy.intervalHours < 1 || policy.intervalHours > 8760
    || !Number.isInteger(policy.keepCount) || policy.keepCount < 1 || policy.keepCount > 100) {
    error.value = '备份间隔须为 1–8760 小时，保留份数须为 1–100。'
    return
  }
  savingPolicy.value = true
  error.value = ''
  try {
    Object.assign(policy, await backupsApi.savePolicy(policy))
    originalPolicy.value = {
      enabled: policy.enabled,
      intervalHours: policy.intervalHours,
      keepCount: policy.keepCount,
    }
    emit('notify', '备份策略已保存。')
  } catch (cause) {
    emit('notify', cause instanceof Error ? cause.message : String(cause), 'error')
  } finally {
    savingPolicy.value = false
  }
}

function fillPolicyDefaults() {
  policy.intervalHours = 24
  policy.keepCount = 10
}

function resetPolicy() {
  if (!originalPolicy.value) return
  Object.assign(policy, originalPolicy.value)
  error.value = ''
}

async function createAll() {
  busy.value = true
  error.value = ''
  try {
    const results = await Promise.allSettled(kinds.map(kind => backupsApi.create(kind.value)))
    const completed = results.filter(result => result.status === 'fulfilled').length
    await Promise.all([refreshBackupEntries(), backupsApi.policy().then(saved => Object.assign(policy, saved))])
    if (completed !== kinds.length) {
      const failed = results.flatMap((result, index) => result.status === 'rejected' ? [kinds[index].label] : [])
      emit('notify', `立即备份未全部完成：已完成 ${completed}/${kinds.length} 类；失败：${failed.join('、')}。`, 'error')
      return
    }
    emit('notify', '已立即备份全部分类，备份保存在服务端。')
  } catch (cause) {
    emit('notify', cause instanceof Error ? cause.message : String(cause), 'error')
  } finally {
    busy.value = false
  }
}

async function exportBundle() {
  busy.value = true
  try {
    const file = await backupsApi.bundle()
    saveFile(file.fileName, file.content)
    emit('notify', '已导出所有分类的 YAML 备份文件。')
  } catch (cause) {
    emit('notify', cause instanceof Error ? cause.message : String(cause), 'error')
  } finally {
    busy.value = false
  }
}

function openFileImport() {
  fileName.value = ''
  importError.value = ''
  documentValue.value = null
  selectedKinds.value = []
  selectedWorkspaces.value = []
  mode.value = 'merge'
  progress.value = ''
  if (fileInput.value) {
    fileInput.value.value = ''
    fileInput.value.click()
  }
}

async function openBackupImport() {
  backupImportError.value = ''
  selectedBackupKind.value = 'tasks'
  selectedBackupId.value = ''
  backupImportOpen.value = true
  try {
    await refreshBackupEntries()
    selectedBackupId.value = backupEntries.tasks[0]?.id ?? ''
  } catch (cause) {
    backupImportError.value = cause instanceof Error ? cause.message : String(cause)
  }
}

function selectBackupKind(value: BackupKind) {
  selectedBackupKind.value = value
  selectedBackupId.value = backupEntries[value][0]?.id ?? ''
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
    documentValue.value = normalizeBackupDocument(parse(await file.text(), { maxAliasCount: 50 }))
    const available = availableKinds.value
    selectedKinds.value = available.map(kind => kind.value)
    selectedWorkspaces.value = restoreWorkspaces.value
  } catch (cause) {
    importError.value = cause instanceof Error ? cause.message : String(cause)
  }
}

function normalizeBackupDocument(input: unknown): Record<string, unknown> {
  let value = input
  if (!record(value)) throw new Error('YAML 顶层必须是对象。')
  const parsed = value

  // Both old category-only snapshots and new server snapshots are restorable.
  const legacyKind = kinds.find(kind => parsed.apiVersion === 'crabscheduler.io/backup/v1' && parsed.kind === kind.value)
  if (legacyKind) {
    value = {
      apiVersion: 'crabscheduler.io/backup-bundle/v1',
      kind: 'backup-bundle',
      createdAt: parsed.createdAt,
      categories: { [legacyKind.value]: parsed },
    }
  }

  if (!record(value) || value.apiVersion !== 'crabscheduler.io/backup-bundle/v1'
    || value.kind !== 'backup-bundle' || !record(value.categories)) {
    throw new Error('文件不是 Crabscheduler 备份 YAML。')
  }
  for (const kind of kinds) {
    const category = value.categories[kind.value]
    if (category !== undefined
      && (!record(category) || category.apiVersion !== 'crabscheduler.io/backup/v1' || category.kind !== kind.value)) {
      throw new Error(`备份中的“${kind.label}”分类格式无效。`)
    }
  }
  if (!kinds.some(kind => Object.hasOwn(value.categories as object, kind.value))) {
    throw new Error('备份文件中没有可恢复的分类。')
  }
  return value
}

async function readServerBackup() {
  const backup = selectedBackup.value
  if (!backup || restoring.value) return
  restoring.value = true
  backupImportError.value = ''
  try {
    const file = await backupsApi.read(selectedBackupKind.value, backup.id)
    if (new Blob([file.content]).size > 16 * 1024 * 1024) throw new Error('YAML 文件不能超过 16 MiB。')
    fileName.value = file.fileName
    documentValue.value = normalizeBackupDocument(parse(file.content, { maxAliasCount: 50 }))
    selectedKinds.value = availableKinds.value.map(kind => kind.value)
    selectedWorkspaces.value = restoreWorkspaces.value
    importError.value = ''
    importOpen.value = true
    backupImportOpen.value = false
  } catch (cause) {
    backupImportError.value = cause instanceof Error ? cause.message : String(cause)
  } finally {
    restoring.value = false
  }
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`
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
  if (data.scriptFilters !== undefined) {
    if (!record(data.scriptFilters) || !Array.isArray(data.scriptFilters.hidePatterns)) {
      throw new Error('参数配置 YAML 中的 scriptFilters 格式无效。')
    }
    await settingsApi.saveScriptFilters(data.scriptFilters.hidePatterns as string[])
  }
  await executionRuntimesApi.save(data.executionRuntimes as Awaited<ReturnType<typeof executionRuntimesApi.list>>)
  await webhooksApi.save(data.webhooks as Awaited<ReturnType<typeof webhooksApi.list>>)
  if (data.webhookDefaults !== undefined) {
    if (!record(data.webhookDefaults)) throw new Error('参数配置 YAML 中的 webhookDefaults 格式无效。')
    await settingsApi.saveWebhookDefaults(data.webhookDefaults as unknown as WebhookDefaults)
  }
}

async function restore() {
  const value = documentValue.value
  if (!value || restoring.value) return
  restoring.value = true
  importError.value = ''
  progress.value = ''
  let imported = 0
  let skipped = 0
  const warnings: string[] = []
  const completed: BackupKind[] = []
  try {
    for (const kind of selectedKinds.value) {
      progress.value = `正在恢复${kinds.find(item => item.value === kind)?.label ?? kind}…`
      const category = bundleCategories.value[kind]
      if (!record(category)) throw new Error(`备份中缺少“${kind}”分类。`)
      if (kind === 'settings') {
        await importSettings(category)
      } else {
        const workspaceIds = kind === 'tasks' || kind === 'workflows'
          ? selectedWorkspaces.value.filter(id => sourceWorkspaceIds(category).includes(id))
          : []
        if ((kind === 'tasks' || kind === 'workflows') && !workspaceIds.length) {
          throw new Error(`“${kind === 'tasks' ? '任务' : '工作流'}”没有选择可恢复的工作空间。`)
        }
        const result = await backupsApi.restore(kind, category, workspaceIds, mode.value)
        imported += result.imported
        skipped += result.skipped
        warnings.push(...result.warnings)
      }
      completed.push(kind)
    }
    importOpen.value = false
    progress.value = ''
    const completedLabels = completed.map(kind => kinds.find(item => item.value === kind)?.label ?? kind)
    emit('notify', `已恢复：${completedLabels.join('、')}。新增或更新 ${imported} 项，跳过 ${skipped} 项。${warnings.join(' ')}`)
  } catch (cause) {
    const message = cause instanceof Error ? cause.message : String(cause)
    const completedLabels = completed.map(kind => kinds.find(item => item.value === kind)?.label ?? kind)
    emit('notify', completedLabels.length
      ? `恢复失败：${message}（已完成：${completedLabels.join('、')}；其余分类未处理）`
      : `恢复失败：${message}`, 'error')
    progress.value = ''
  } finally {
    restoring.value = false
  }
}

function sourceWorkspaceIds(document: Record<string, unknown>): string[] {
  if (!Array.isArray(document.workspaces)) return []
  return document.workspaces.flatMap(space => record(space) && typeof space.id === 'string' ? [space.id] : [])
}

onMounted(load)
</script>

<style scoped>
.backup-manager {
  max-width: 980px;
}
</style>
