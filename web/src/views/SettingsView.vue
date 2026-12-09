<template>
  <div class="settings-page">
    <div class="page-header">
      <div>
        <h1 class="page-title">{{ settingsTabTitle(tab) }}</h1>
        <div class="page-subtitle">{{ tabSubtitles[tab] }}</div>
      </div>
    </div>

    <v-tabs v-model="tab" color="primary" density="compact" class="mb-4 settings-tabs" show-arrows>
      <v-tab v-if="isAdmin" value="users">{{ $t('用户管理') }}</v-tab>
      <v-tab v-if="isAdmin" value="workspaces">{{ $t('工作空间') }}</v-tab>
      <v-tab value="general">{{ $t('参数配置') }}</v-tab>
      <v-tab v-if="isAdmin" value="nodes">{{ $t('服务端节点') }}</v-tab>
    </v-tabs>

    <v-window v-model="tab">
      <v-window-item v-if="isAdmin" value="users">
        <UsersPanel />
      </v-window-item>

      <v-window-item v-if="isAdmin" value="workspaces">
        <WorkspacesPanel @notify="showNotification" />
      </v-window-item>

      <v-window-item value="general">
        <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
        <v-progress-linear v-if="loading" color="primary" indeterminate />
        <v-btn v-else-if="!current" @click="load">{{ $t('重试') }}</v-btn>

        <v-row v-if="current" class="settings-grid">
      <v-col cols="12" md="6">
        <v-card class="surface-card settings-card h-100">
          <v-card-title class="settings-card-title">
            <v-avatar color="primary" variant="tonal" size="40"><v-icon icon="mdi-heart-pulse" /></v-avatar>
            <div class="min-width-0">
              <div class="section-title">{{ $t('Agent 上报与离线检测') }}</div>
              <div class="text-caption text-medium-emphasis font-weight-regular">
                {{ current.updatedAt ? $t('自定义配置') : $t('系统默认') }} ·
                {{ current.updatedAt ? new Date(current.updatedAt).toLocaleString() : $t('尚未修改') }}
              </div>
            </div>
          </v-card-title>
          <v-form @submit.prevent="save">
            <v-card-text>
              <div class="settings-field-stack">
                <v-text-field
                  v-for="field in fields" :key="field.key" v-model="draft[field.key]"
                  :label="field.label" type="number" min="1" :max="maxSeconds" step="1"
                  :hint="$t('当前生效：') + current.agentHeartbeat[field.key] + $t(' 秒。') + field.hint"
                  :suffix="$t('秒')" persistent-hint variant="outlined" :readonly="!isAdmin" :disabled="saving"
                />
              </div>
              <p class="text-body-2 text-medium-emphasis">{{ $t('离线超时必须大于 Agent 上报间隔，且不小于离线检查间隔。建议为网络抖动和节点接收新配置留出余量。') }}</p>
              <p v-if="dirty && validation" class="text-error text-body-2 mt-2" role="status">{{ validation }}</p>
            </v-card-text>
            <v-card-actions v-if="isAdmin" class="settings-actions px-4 pb-4">
              <v-btn variant="text" :disabled="heartbeatUsesDefaults || saving" @click="fillHeartbeatDefaults">{{ $t('填入默认值') }}</v-btn>
              <v-btn variant="text" :disabled="!dirty || saving" @click="reset">{{ $t('撤销修改') }}</v-btn>
              <v-spacer />
              <v-btn type="submit" color="primary" variant="flat" :disabled="!dirty || !!validation" :loading="saving">{{ $t('保存配置') }}</v-btn>
            </v-card-actions>
          </v-form>
        </v-card>
      </v-col>

      <v-col v-if="current.logCapture" cols="12" md="6">
        <v-card class="surface-card settings-card h-100">
          <v-card-title class="settings-card-title">
            <v-avatar color="info" variant="tonal" size="40"><v-icon icon="mdi-text-box-outline" /></v-avatar>
            <div><div class="section-title">{{ $t('执行日志回传') }}</div><div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('标准输出和标准错误分别截取，不合并') }}</div></div>
          </v-card-title>
          <v-form @submit.prevent="saveLogCapture">
            <v-card-text>
              <div class="settings-field-stack">
                <v-text-field v-for="field in logFields" :key="field.key" v-model="logDraft[field.key]"
                  :label="field.label" type="number" :min="field.min" :max="field.max" step="1"
                  :hint="$t('当前生效：') + (current.logCapture[field.key] ?? '—') + ' ' + field.unit + $t('。')"
                  :suffix="field.unit" persistent-hint variant="outlined" :readonly="!isAdmin" :disabled="saving" />
              </div>
              <p class="text-body-2 text-medium-emphasis">{{ $t('行数设为 0 表示不保留对应部分。大小上限对 stdout 和 stderr 分别生效，默认每流 256 KiB，最高 10240 KiB（10 MiB）。新配置在 Agent 下次领取任务时生效。') }}</p>
              <p v-if="logDirty && logValidation" class="text-error text-body-2 mt-2" role="status">{{ logValidation }}</p>
            </v-card-text>
            <v-card-actions v-if="isAdmin" class="settings-actions px-4 pb-4">
              <v-btn variant="text" :disabled="logUsesDefaults || saving" @click="fillLogDefaults">{{ $t('填入默认值') }}</v-btn>
              <v-btn variant="text" :disabled="!logDirty || saving" @click="resetLogCapture">{{ $t('撤销修改') }}</v-btn>
              <v-spacer />
              <v-btn type="submit" color="primary" variant="flat" :disabled="!logDirty || !!logValidation || saving">{{ $t('保存日志配置') }}</v-btn>
            </v-card-actions>
          </v-form>
        </v-card>
      </v-col>

      <v-col v-if="current.retention" cols="12" md="6">
        <v-card class="surface-card settings-card h-100">
          <v-card-title class="settings-card-title">
            <v-avatar color="warning" variant="tonal" size="40"><v-icon icon="mdi-database-clock-outline" /></v-avatar>
            <div><div class="section-title">{{ $t('数据保留与清理') }}</div><div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('各工作空间分别清理，设为 0 可关闭') }}</div></div>
          </v-card-title>
          <v-form @submit.prevent="saveRetention">
            <v-card-text>
              <div class="settings-field-stack">
                <v-text-field v-for="field in retentionFields" :key="field.key" v-model="retentionDraft[field.key]"
                  :label="field.label" type="number" min="0" :max="maxRetention" step="1"
                  :hint="$t('默认：') + field.defaultValue + ' ' + field.unit + $t('；当前生效：') + (current.retention[field.key] || $t('关闭')) + $t('。') + field.hint"
                  :suffix="field.unit" persistent-hint variant="outlined" :readonly="!isAdmin" :disabled="saving" />
              </div>
              <p v-if="retentionDirty && retentionValidation" class="text-error text-body-2 mt-2" role="status">{{ retentionValidation }}</p>
            </v-card-text>
            <v-card-actions v-if="isAdmin" class="settings-actions px-4 pb-4 flex-wrap">
              <v-btn variant="text" :disabled="saving || retentionUsesDefaults" @click="fillRetentionDefaults">{{ $t('填入默认值') }}</v-btn>
              <v-btn variant="text" :disabled="!retentionDirty || saving" @click="resetRetention">{{ $t('撤销修改') }}</v-btn>
              <v-spacer />
              <v-btn type="submit" color="primary" variant="flat" :disabled="!retentionDirty || !!retentionValidation || saving"
                :loading="saving">{{ $t('保存保留配置') }}</v-btn>
            </v-card-actions>
          </v-form>
        </v-card>
      </v-col>

      <v-col v-if="current" cols="12" md="6">
        <v-card class="surface-card settings-card h-100">
          <v-card-title class="settings-card-title">
            <v-avatar color="deep-orange" variant="tonal" size="40"><v-icon icon="mdi-shield-alert-outline" /></v-avatar>
            <div>
              <div class="section-title">{{ $t('连续失败保护') }}</div>
              <div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('连续失败的批次达到阈值后自动停用，避免定时任务空转') }}</div>
            </div>
          </v-card-title>
          <v-form @submit.prevent="saveFailureGuard">
            <v-card-text>
              <div class="settings-field-stack">
                <v-text-field v-model="guardDraft" :label="$t('连续失败批次上限')" type="number" min="0" :max="maxAutoDisable"
                  step="1" :suffix="$t('批')"
                  :hint="$t('默认：') + defaultAutoDisable + $t(' 批；当前生效：') + (current.autoDisableAfterFailures || $t('关闭')) + $t('。')"
                  persistent-hint variant="outlined" :readonly="!isAdmin" :disabled="saving" />
              </div>
              <p class="text-body-2 text-medium-emphasis">{{ $t('重试共享同一个触发批次，一批无论尝试几次只算一次失败；成功一次或手动取消都会清零。设为 0 表示关闭保护。命中后仅停止定时调度，手动运行仍然可用，重新启用即恢复。') }}</p>
              <p v-if="guardDirty && guardValidation" class="text-error text-body-2 mt-2" role="status">{{ guardValidation }}</p>
            </v-card-text>
            <v-card-actions v-if="isAdmin" class="settings-actions px-4 pb-4">
              <v-btn variant="text" :disabled="guardDraft === String(defaultAutoDisable) || saving" @click="guardDraft = String(defaultAutoDisable)">{{ $t('填入默认值') }}</v-btn>
              <v-btn variant="text" :disabled="!guardDirty || saving" @click="resetFailureGuard">{{ $t('撤销修改') }}</v-btn>
              <v-spacer />
              <v-btn type="submit" color="primary" variant="flat" :disabled="!guardDirty || !!guardValidation || saving"
                :loading="saving">{{ $t('保存保护配置') }}</v-btn>
            </v-card-actions>
          </v-form>
        </v-card>
      </v-col>

      <v-col v-if="isAdmin" cols="12" md="6">
        <v-card class="surface-card settings-card h-100">
          <v-card-title class="settings-card-title">
            <v-avatar color="info" variant="tonal" size="40"><v-icon icon="mdi-backup-restore" /></v-avatar>
            <div><div class="section-title">{{ $t('备份与恢复') }}</div><div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('导出或恢复 YAML 配置数据') }}</div></div>
          </v-card-title>
          <BackupManagementCard @notify="showNotification" />
        </v-card>
      </v-col>

      <v-col v-if="isAdmin" cols="12" md="6">
        <v-card class="surface-card settings-card h-100">
          <v-card-title class="settings-card-title">
            <v-avatar color="success" variant="tonal" size="40"><v-icon icon="mdi-console-line" /></v-avatar>
            <div><div class="section-title">{{ $t('任务运行时') }}</div><div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('配置任务可使用的执行环境') }}</div></div>
          </v-card-title>
          <ExecutionRuntimesCard @notify="showNotification" />
        </v-card>
      </v-col>

      <v-col v-if="isAdmin" cols="12" md="6">
        <v-card class="surface-card settings-card h-100">
          <v-card-title class="settings-card-title">
            <v-avatar color="secondary" variant="tonal" size="40"><v-icon icon="mdi-webhook" /></v-avatar>
            <div><div class="section-title">{{ $t('回调通知') }}</div><div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('管理任务执行事件的 Webhook') }}</div></div>
          </v-card-title>
          <WebhooksCard @notify="showNotification" />
        </v-card>
      </v-col>

        </v-row>
      </v-window-item>

      <v-window-item v-if="isAdmin" value="nodes">
        <ServerNodesPanel />
      </v-window-item>
    </v-window>

    <v-snackbar v-model="notificationOpen" :color="notificationColor" timeout="3000" location="bottom right">
      {{ notificationMessage }}
    </v-snackbar>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { settingsApi } from '@/api/settings'
import { isAdmin } from '@/api/auth'
import ExecutionRuntimesCard from '@/components/ExecutionRuntimesCard.vue'
import ServerNodesPanel from '@/components/ServerNodesPanel.vue'
import UsersPanel from '@/components/UsersPanel.vue'
import WebhooksCard from '@/components/WebhooksCard.vue'
import WorkspacesPanel from '@/components/WorkspacesPanel.vue'
import BackupManagementCard from '@/components/BackupManagementCard.vue'
import type { AgentHeartbeatPolicy, LogCapturePolicy, RetentionPolicy, RuntimeSettings } from '@/types'
import { settingsTabFromQuery, settingsTabTitle, type SettingsTab } from '@/utils/pageTitle'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const maxSeconds = 2147483647
// Labels/hints must be computed: a snapshot taken at setup would not follow a
// language switch. The `key`/`defaultValue` parts stay stable.
const fields = computed(() => [
  { key: 'pollIntervalSecs' as const, label: t('Agent 上报间隔'), defaultValue: 30, hint: t('有空闲容量时用于设置长轮询最长等待时间（最多 25 秒）；容量已满时，Agent 按此间隔上报心跳并续租。') },
  { key: 'checkIntervalSecs' as const, label: t('离线检查间隔'), defaultValue: 5, hint: t('服务端扫描各节点最近一次上报的频率。') },
  { key: 'offlineAfterSecs' as const, label: t('离线超时'), defaultValue: 60, hint: t('节点超过此时长未上报将标记为离线；未持续上报的运行也会标记为失败。') },
])
const maxLines = 10_000
const logFields = computed(() => [
  { key: 'headLines' as const, label: t('头部保留行数'), min: 0, max: maxLines, unit: t('行'), defaultValue: 100 },
  { key: 'tailLines' as const, label: t('尾部保留行数'), min: 0, max: maxLines, unit: t('行'), defaultValue: 1000 },
  { key: 'maxStreamKiB' as const, label: t('单流日志大小上限'), min: 1, max: 10240, unit: 'KiB', defaultValue: 256 },
])
const maxAutoDisable = 100
const defaultAutoDisable = 10
const maxRetention = 4_294_967_295
const retentionFields = computed(() => [
  { key: 'runRetentionDays' as const, label: t('执行记录保留天数'), unit: t('天'), defaultValue: 30, hint: t('按完成时间删除过期记录和日志，此操作不可撤销。') },
  { key: 'scriptReleaseRetentionCount' as const, label: t('服务端发布版本保留数'), unit: t('个'), defaultValue: 10, hint: t('仍被执行记录引用的版本继续保留。') },
  { key: 'agentReleaseRetentionCount' as const, label: t('Agent 本地版本保留数'), unit: t('个'), defaultValue: 5, hint: t('当前发布、待领取或执行中的版本继续保留。') },
])

const draft = reactive({ pollIntervalSecs: '', checkIntervalSecs: '', offlineAfterSecs: '' })
const logDraft = reactive({ headLines: '', tailLines: '', maxStreamKiB: '' })
const retentionDraft = reactive({ runRetentionDays: '', scriptReleaseRetentionCount: '', agentReleaseRetentionCount: '' })
const guardDraft = ref('')
const route = useRoute()
const router = useRouter()
const tab = ref<SettingsTab>(settingsTabFromQuery(route.query.tab))

/// Each tab is its own page, so the heading carries its own summary.
const tabSubtitles = computed<Record<SettingsTab, string>>(() => ({
  users: t('控制台账号、角色与密码管理'),
  workspaces: t('创建空间并指定服务器上的脚本目录'),
  general: t('Agent 上报、日志回传、数据保留、连续失败保护、运行时与备份恢复'),
  nodes: t('控制平面进程本身的状态与运行日志'),
}))

// Keep the active tab in the URL so links like /settings?tab=users keep working.
watch(tab, (value) => {
  const query = { ...route.query }
  if (value === 'general') delete query.tab
  else query.tab = value
  if (route.query.tab !== query.tab) void router.replace({ query })
})

// Users and server logs are administrator-only; fall back if the role changes.
watch(isAdmin, (admin) => {
  if (!admin && tab.value !== 'general') tab.value = 'general'
}, { immediate: true })

const current = ref<RuntimeSettings | null>(null)
const loading = ref(true)
const saving = ref(false)
const error = ref('')
const notificationOpen = ref(false)
const notificationMessage = ref('')
const notificationColor = ref<'success' | 'error'>('success')

function showNotification(message: string, color: 'success' | 'error' = 'success') {
  notificationMessage.value = message
  notificationColor.value = color
  notificationOpen.value = true
}

const policy = computed<AgentHeartbeatPolicy>(() => ({
  pollIntervalSecs: Number(draft.pollIntervalSecs),
  checkIntervalSecs: Number(draft.checkIntervalSecs),
  offlineAfterSecs: Number(draft.offlineAfterSecs),
}))
const heartbeatUsesDefaults = computed(() => fields.value.every(({ key, defaultValue }) => policy.value[key] === defaultValue))
const dirty = computed(() => fields.value.some(({ key }) => policy.value[key] !== current.value?.agentHeartbeat[key]))
const validation = computed(() => {
  if (Object.values(policy.value).some(value => !Number.isInteger(value) || value < 1 || value > maxSeconds)) {
    return t('请输入有效的整数秒数。')
  }
  const { pollIntervalSecs, checkIntervalSecs, offlineAfterSecs } = policy.value
  if (offlineAfterSecs <= pollIntervalSecs) return t('离线超时必须大于 Agent 上报间隔。')
  if (offlineAfterSecs < checkIntervalSecs) return t('离线超时不能小于离线检查间隔。')
  return ''
})
const logPolicy = computed<LogCapturePolicy>(() => ({
  headLines: logDraft.headLines === '' ? NaN : Number(logDraft.headLines),
  tailLines: logDraft.tailLines === '' ? NaN : Number(logDraft.tailLines),
  maxStreamKiB: Number(logDraft.maxStreamKiB),
}))
const logUsesDefaults = computed(() => logFields.value.every(({ key, defaultValue }) => logPolicy.value[key] === defaultValue))
const logDirty = computed(() => logFields.value.some(({ key }) => logPolicy.value[key] !== current.value?.logCapture?.[key]))
const logValidation = computed(() => {
  for (const { key, min, max, label, unit } of logFields.value) {
    const value = logPolicy.value[key]
    if (!Number.isInteger(value) || value < min || value > max) {
      return t('{label}须为 {min} 到 {max} {unit}之间的整数。', { label, min, max, unit })
    }
  }
  return ''
})
const guardDirty = computed(() => guardDraft.value !== String(current.value?.autoDisableAfterFailures))
const guardValidation = computed(() => {
  const value = Number(guardDraft.value)
  if (guardDraft.value === '' || !Number.isInteger(value) || value < 0 || value > maxAutoDisable) {
    return t('连续失败批次须为 0 到 {maxAutoDisable} 之间的整数，0 表示关闭。', { maxAutoDisable })
  }
  return ''
})
const retentionDirty = computed(() => retentionFields.value.some(({ key }) => retentionDraft[key] !== String(current.value?.retention?.[key])))
const retentionUsesDefaults = computed(() => retentionFields.value.every(({ key, defaultValue }) => retentionDraft[key] === String(defaultValue)))
const retentionValidation = computed(() => {
  for (const { key, label } of retentionFields.value) {
    const value = Number(retentionDraft[key])
    if (retentionDraft[key] === '' || !Number.isInteger(value) || value < 0 || value > maxRetention) {
      return t('{label}须为 0 到 {maxRetention} 之间的整数。', { label, maxRetention })
    }
  }
  return ''
})

function reset() {
  const settings = current.value
  if (settings) for (const { key } of fields.value) draft[key] = String(settings.agentHeartbeat[key])
}

function fillHeartbeatDefaults() {
  for (const { key, defaultValue } of fields.value) draft[key] = String(defaultValue)
}

function resetLogCapture() {
  const settings = current.value
  if (settings?.logCapture) for (const { key } of logFields.value) logDraft[key] = String(settings.logCapture[key] ?? '')
}

function fillLogDefaults() {
  for (const { key, defaultValue } of logFields.value) logDraft[key] = String(defaultValue)
}

function resetRetention() {
  const retention = current.value?.retention
  if (retention) for (const { key } of retentionFields.value) retentionDraft[key] = String(retention[key])
}

function fillRetentionDefaults() {
  for (const { key, defaultValue } of retentionFields.value) retentionDraft[key] = String(defaultValue)
}

function resetFailureGuard() {
  guardDraft.value = String(current.value?.autoDisableAfterFailures ?? defaultAutoDisable)
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    current.value = await settingsApi.get()
    reset()
    resetLogCapture()
    resetRetention()
    fillRetentionDefaults()
    resetFailureGuard()
  } catch (err) {
    error.value = err instanceof Error ? err.message : t('加载参数配置失败')
  } finally {
    loading.value = false
  }
}

async function save() {
  if (saving.value || !dirty.value || validation.value) return
  saving.value = true
  error.value = ''
  try {
    current.value = await settingsApi.save(policy.value)
    reset()
    showNotification(t('配置已保存。服务端立即采用新策略，Agent 在下一次上报时收到新的上报间隔。'))
  } catch (err) {
    showNotification(err instanceof Error ? err.message : t('保存失败'), 'error')
  } finally {
    saving.value = false
  }
}

async function saveLogCapture() {
  if (saving.value || !logDirty.value || logValidation.value) return
  saving.value = true
  error.value = ''
  try {
    current.value = await settingsApi.saveLogCapture(logPolicy.value)
    resetLogCapture()
    showNotification(t('日志配置已保存，Agent 在下次领取任务时采用新配置。'))
  } catch (err) {
    showNotification(err instanceof Error ? err.message : t('保存日志配置失败'), 'error')
  } finally {
    saving.value = false
  }
}

async function saveRetention() {
  if (saving.value || !retentionDirty.value || retentionValidation.value) return
  const policy: RetentionPolicy = {
    runRetentionDays: Number(retentionDraft.runRetentionDays),
    scriptReleaseRetentionCount: Number(retentionDraft.scriptReleaseRetentionCount),
    agentReleaseRetentionCount: Number(retentionDraft.agentReleaseRetentionCount),
  }
  saving.value = true
  error.value = ''
  try {
    current.value = await settingsApi.saveRetention(policy)
    resetRetention()
    showNotification(t('保留配置已保存。服务端自动开始检查，Agent 在下次上报时收到新配置。'))
  } catch (err) {
    showNotification(err instanceof Error ? err.message : t('保存保留配置失败'), 'error')
  } finally {
    saving.value = false
  }
}

async function saveFailureGuard() {
  if (saving.value || !guardDirty.value || guardValidation.value) return
  saving.value = true
  error.value = ''
  try {
    current.value = await settingsApi.saveFailureGuard(Number(guardDraft.value))
    resetFailureGuard()
    showNotification(t('连续失败保护已保存，立即生效。'))
  } catch (err) {
    showNotification(err instanceof Error ? err.message : t('保存保护配置失败'), 'error')
  } finally {
    saving.value = false
  }
}

onMounted(load)
</script>

<style scoped>
.settings-page {
  max-width: 1280px;
}

.settings-grid {
  margin-top: 4px;
}

.settings-card {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.settings-card > :deep(.v-form),
.settings-card > :deep(.settings-card-content),
.settings-card > :deep(.settings-card-content > .v-form) {
  display: flex;
  flex: 1 1 auto;
  flex-direction: column;
  min-height: 0;
}

.settings-card > :deep(.v-form > .v-card-text),
.settings-card > :deep(.settings-card-content > .v-card-text) {
  flex: 1 0 auto;
}

.settings-card :deep(.settings-field-stack) {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.settings-card :deep(.settings-field-grid) {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
}

.settings-card :deep(.settings-field-full) {
  grid-column: 1 / -1;
}

.settings-card :deep(.settings-actions) {
  flex: 0 0 auto;
  min-height: 72px;
  margin-top: auto;
  padding: 8px 16px 16px !important;
}

.settings-card :deep(.settings-actions.flush-inline) {
  padding-inline: 0 !important;
}

.settings-card-title {
  display: flex;
  align-items: center;
  gap: 12px;
  white-space: normal;
  padding: 20px 20px 12px;
}

@media (max-width: 359.98px) {
  .settings-card :deep(.settings-actions > .v-btn) {
    flex: 1 1 100%;
  }

  .settings-card :deep(.settings-actions > .v-spacer) {
    display: none;
  }
}

@media (max-width: 599.98px) {
  .settings-card :deep(.settings-field-grid) {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
