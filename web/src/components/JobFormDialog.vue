<template>
  <v-dialog v-model="open" max-width="760" :fullscreen="xs" :persistent="saving" scrollable aria-labelledby="job-form-title">
    <v-card>
      <v-card-title class="d-flex align-center ga-3 pt-5 px-6">
        <v-icon
          :icon="isEditing ? 'mdi-pencil-outline' : 'mdi-plus-circle-outline'"
          color="primary"
        />
        <span id="job-form-title">{{ isEditing ? $t('编辑任务') : (form.resident ? $t('新建常驻任务') : $t('新建任务')) }}</span>
      </v-card-title>

      <v-card-text class="px-4 px-sm-6 break-anywhere">
        <v-alert
          v-if="error"
          type="error"
          variant="tonal"
          density="compact"
          class="mb-4"
        >
          {{ error }}
        </v-alert>

        <v-tabs v-model="activeTab" color="primary" grow class="mb-3">
          <v-tab value="basic">{{ $t('基本') }}</v-tab>
          <v-tab value="execution">{{ $t('执行节点') }}</v-tab>
          <v-tab value="notifications">{{ $t('回调通知') }}</v-tab>
        </v-tabs>

        <!-- `tabbed-window` keeps the first field's floating label clear of the
             window's top clip; see main.css. -->
        <v-window v-model="activeTab" :touch="false" class="tabbed-window">
          <v-window-item value="basic">
            <v-row dense>
              <v-col cols="12">
                <v-text-field v-model="form.name" :label="$t('任务名称')" :placeholder="$t('例如 nightly-report')" hide-details="auto" />
              </v-col>
              <v-col cols="12">
                <v-text-field v-model="form.description" :label="$t('描述（可选）')" hide-details="auto" />
              </v-col>
              <v-col cols="12">
                <v-combobox v-model="form.groupName" :items="groupOptions" :loading="groupsLoading"
                  :label="$t('分组（可选）')" :hint="$t('输入名称可新建分组；清空表示不分组')"
                  persistent-hint clearable :no-data-text="$t('输入名称即可新建分组')" />
              </v-col>
              <v-col cols="12">
                <v-switch v-if="!residentOnly" v-model="form.resident" color="primary" :label="$t('常驻任务')" density="compact" hide-details />
                <div v-if="form.resident" class="text-caption text-medium-emphasis">{{ $t('Agent 会持续运行此任务；失败后按下方失败自动重试的配置重新运行（默认无限次），正常退出后停止。禁用任务会停止进程。') }}</div>
              </v-col>
              <v-col v-if="!form.resident" cols="12" md="6">
                <v-select v-model="form.scheduleKind" :items="scheduleOptions" item-title="title" item-value="value"
                  :label="$t('调度方式')" hide-details="auto" />
              </v-col>
              <v-col v-if="!form.resident && form.scheduleKind === 'cron'" cols="12">
                <div class="text-body-2 font-weight-medium mb-2">{{ $t('Cron 表达式（UTC）') }}</div>
                <template v-if="legacyCronExpr">
                  <div class="text-caption text-medium-emphasis mb-2">{{ $t('当前任务使用非六段语法，保存时将保留') }}<code>{{ legacyCronExpr }}</code>。
                  </div>
                  <v-btn size="small" variant="tonal" @click="legacyCronExpr = ''">{{ $t('改为六段') }}</v-btn>
                </template>
                <template v-else>
                  <v-row dense>
                    <v-col v-for="(field, index) in cronFields" :key="field.label" cols="4" sm="2">
                      <v-text-field v-model="form.cronParts[index]" :label="field.label"
                        :placeholder="field.placeholder" class="mono" hide-details />
                    </v-col>
                  </v-row>
                  <div class="text-caption text-medium-emphasis mt-2">
                    <code>*</code>{{ $t('表示任意值；星期为 1–7（周日到周六）。例如') }}<code>0 */5 * * * *</code>{{ $t('表示每 5 分钟触发。') }}</div>
                </template>
              </v-col>
              <v-col v-else-if="!form.resident && form.scheduleKind === 'interval'" cols="12">
                <v-text-field v-model="form.intervalExpr" :label="$t('间隔')" :hint="$t('例如 30s、5m、2h、1d')"
                  placeholder="5m" persistent-hint />
              </v-col>
              <v-col v-if="!form.resident" cols="6">
                <v-text-field v-model="form.maxConcurrency" type="number" min="1"
                  :label="$t('最大并发批次')" :hint="$t('一次触发算一个批次')" hide-details="auto" />
              </v-col>
              <v-col v-if="!form.resident" cols="6">
                <v-text-field v-model="form.timeoutSecs" type="number" min="1" :label="$t('超时（秒）')" hide-details="auto" />
              </v-col>
              <v-col v-if="!form.resident" cols="12">
                <v-divider class="my-2" />
                <v-switch v-model="form.retryEnabled" color="primary" density="compact" hide-details
                  :label="$t('失败自动重试')" />
                <div class="text-caption text-medium-emphasis">{{ $t('失败或超时后由服务端重新排队；已取消的运行不会重试。常驻任务的失败自动重启也使用此配置。') }}</div>
              </v-col>
              <template v-if="form.retryEnabled">
                <v-col cols="12" sm="4">
                  <v-text-field v-model="form.retryMaxAttempts" type="number" min="2" max="10" clearable
                    :label="$t('最多尝试次数（含首次）')" :hint="$t('留空表示无限重试')" persistent-hint hide-details="auto" />
                </v-col>
                <v-col cols="12" sm="4">
                  <v-text-field v-model="form.retryDelaySecs" type="number" min="0" max="86400"
                    :label="$t('重试间隔（秒）')" hide-details="auto" />
                </v-col>
                <v-col cols="12" sm="4">
                  <v-select v-model="form.retryBackoff" :items="retryBackoffOptions" :label="$t('退避方式')"
                    hide-details="auto" />
                </v-col>
              </template>
              <v-col cols="12">
                <v-switch v-model="form.enabled" color="primary" :label="$t('启用任务')" density="compact" hide-details />
              </v-col>
            </v-row>
          </v-window-item>

          <v-window-item value="execution">
            <v-row dense>
              <v-col cols="12" md="6">
                <v-select v-model="form.executionMode" :items="executionOptions" :label="$t('执行方式')"
                  :hint="executionHint" persistent-hint />
              </v-col>
              <v-col cols="12" md="6">
                <v-select v-model="form.targetMode" :items="targetOptions" :label="$t('选择候选节点的方式')" hide-details="auto" />
              </v-col>
              <v-col v-if="form.targetMode !== 'labels'" cols="12">
                <v-autocomplete v-model="form.agentIds" :items="agentOptions" :loading="agentsLoading"
                  :disabled="agentsLoading" multiple chips closable-chips item-title="title" item-value="value"
                  :label="$t('候选执行节点')"
                  :hint="form.executionMode === 'all' && form.targetMode === 'nodes' ? '至少选择一个节点' : '留空则不限制节点名单'"
                  persistent-hint :no-data-text="$t('还没有注册的执行节点')" />
                <div v-if="agentsError" class="text-caption text-error mt-1">{{ agentsError }}</div>
              </v-col>
              <v-col v-if="form.targetMode !== 'nodes'" cols="12">
                <v-autocomplete v-model="form.labelIds" :items="labelOptions" :loading="agentsLoading"
                  :disabled="agentsLoading" multiple chips closable-chips :label="$t('任务匹配标签')"
                  :hint="$t('节点必须匹配所有所选标签')" persistent-hint :no-data-text="$t('节点尚未上报任务匹配标签')" />
                <div v-if="agentsError" class="text-caption text-error mt-1">{{ agentsError }}</div>
              </v-col>
              <v-col cols="12" md="6">
                <v-select v-model="runtimeId" :items="runtimeOptions" :loading="runtimesLoading" :label="$t('运行时')"
                  :error-messages="runtimesError ? [runtimesError] : []"
                  :hint="$t('Agent 不检查安装情况；找不到可执行文件时，本次执行失败。')" persistent-hint />
              </v-col>
              <v-col v-if="runtimeId" cols="12" md="6">
                <v-textarea v-model="executionArgs" :label="$t('任务参数')" rows="2" auto-grow
                  placeholder='--verbose "my report"'
                  :hint="$t('在默认参数与发布文件路径后追加。用空格分隔，含空格的参数请加引号。')"
                  persistent-hint />
              </v-col>
              <v-col cols="12">
                <v-textarea v-model="executionEnv" :label="$t('任务环境变量（.env 格式，可选）')" rows="2" auto-grow
                  :placeholder="'APP_ENV=production\nLOG_LEVEL=debug'"
                  :hint="$t('每行一个 NAME=value，同名时覆盖运行时配置。请勿填写密钥。')" persistent-hint />
              </v-col>
              <v-col cols="12">
                <!-- 执行脚本只来自当前发布版本：入队时记录当时的版本与路径，节点按版本执行。 -->
                <div v-if="!scriptsLoading && !scriptsError" class="text-body-2 mb-2">
                  <template v-if="releasedVersion">{{ $t('当前发布版本：') }}<code :title="releasedVersion.id">{{ releasedVersion.id.slice(0, 12) }}</code>
                    <span v-if="releasedVersion.summary" class="text-medium-emphasis"> · {{ releasedVersion.summary }}</span>
                  </template>
                  <template v-else>当前发布版本：{{ releasedVersion === null ? '尚未发布' : '无法获取' }}</template>
                </div>
                <ScriptPathPicker :key="String(open)" v-model="selectedScript" :paths="scriptPaths"
                  :loading="scriptsLoading" :hint="scriptHint"
                  empty-text="当前发布版本中没有文件" />
                <div v-if="scriptsError" class="text-caption text-error mt-1">{{ scriptsError }}</div>
                <div v-else-if="!scriptsLoading && !scriptPaths.length && !(isEditing && legacyCommand)"
                  class="text-caption text-medium-emphasis mt-1">
                  {{ $t('当前没有已发布脚本，请先到') }}
                  <router-link to="/scripts" class="text-primary">{{ $t('脚本管理') }}</router-link>
                  {{ $t('发布版本。') }}
                </div>
              </v-col>
            </v-row>
          </v-window-item>

          <v-window-item value="notifications">
            <v-row dense>
              <v-col v-for="(entry, index) in notifications" :key="index" cols="12">
                <div class="d-flex align-start ga-2">
                  <v-select v-model="entry.webhookId" :items="entryWebhookOptions(index)"
                    :label="notifications.length > 1 ? `${$t('回调通知')} ${index + 1}` : $t('回调通知')"
                    :loading="webhooksLoading" :disabled="webhooksLoading || !!webhooksError"
                    :error-messages="webhooksError" hide-details="auto" class="flex-grow-1" />
                  <v-select v-model="entry.events" :items="notificationOptions" :label="$t('通知事件')"
                    multiple chips :disabled="webhooksLoading || !!webhooksError" hide-details="auto"
                    class="flex-grow-1" />
                  <v-btn icon="mdi-close" variant="text" size="small" :aria-label="$t('移除此通知')"
                    :title="$t('移除此通知')" :disabled="webhooksLoading || !!webhooksError"
                    class="mt-1" @click="notifications.splice(index, 1)" />
                </div>
              </v-col>
              <v-col cols="12">
                <v-btn variant="tonal" prepend-icon="mdi-plus" :disabled="webhooksLoading || !!webhooksError"
                  @click="notifications.push({ webhookId: '', events: [...defaultEvents] })">
                  {{ $t('添加通知') }}
                </v-btn>
              </v-col>
              <v-col cols="12">
                <div class="text-caption text-medium-emphasis">{{ $t('失败通知包含执行失败和超时；手动取消不会通知。') }}</div>
              </v-col>
              <v-col v-if="!webhooksLoading && !webhooksError && !webhooks.length" cols="12">
                <div class="text-body-2 text-medium-emphasis">{{ $t('尚未配置可用的 Webhook。请先到') }}<router-link to="/settings" class="text-primary">{{ $t('管理节点 → 参数配置 → 回调通知') }}</router-link>{{ $t('添加通知地址。') }}</div>
              </v-col>
            </v-row>
          </v-window-item>
        </v-window>
      </v-card-text>

      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="saving" @click="close">{{ $t('取消') }}</v-btn>
        <v-btn color="primary" :loading="saving" @click="submit">
          {{ isEditing ? '保存修改' : '创建任务' }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { useDisplay } from 'vuetify'

import { agentsApi, jobGroupsApi, jobsApi, scriptsApi } from '@/api'
import { executionRuntimesApi } from '@/api/executionRuntimes'
import { settingsApi } from '@/api/settings'
import { webhooksApi } from '@/api/webhooks'
import ScriptPathPicker from '@/components/ScriptPathPicker.vue'
import type { Agent, ExecutionRuntimeOption, GitVersion, JobExecution, JobExecutionMode, JobGroupView, JobRetryPolicy, JobView, NotificationEvent, NotificationTarget, RetryBackoff, ScheduleKind, WebhookOption } from '@/types'
import { formatArgs, formatEnv, parseArgs, parseEnv } from '@/utils/executionOptions'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const { xs } = useDisplay()

const props = defineProps<{
  modelValue: boolean
  job: JobView | null
  /// 新建时固定为常驻任务（隐藏“常驻任务”开关，重试默认无限次）；编辑时忽略。
  presetResident?: boolean
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
  (event: 'saved', job: JobView): void
}>()

interface JobFormState {
  name: string
  description: string
  groupName: string | null
  workingDir: string
  agentIds: string[]
  labelIds: string[]
  targetMode: 'nodes' | 'labels' | 'both'
  executionMode: JobExecutionMode
  scheduleKind: ScheduleKind
  resident: boolean
  cronParts: string[]
  intervalExpr: string
  maxConcurrency: string
  timeoutSecs: string
  retryEnabled: boolean
  retryMaxAttempts: string
  retryDelaySecs: string
  retryBackoff: RetryBackoff
  enabled: boolean
}

const cronFields = computed(() => [
  { label: t('秒'), placeholder: '0–59' },
  { label: t('分'), placeholder: '0–59' },
  { label: t('时'), placeholder: '0–23' },
  { label: t('日'), placeholder: '1–31' },
  { label: t('月'), placeholder: '1–12' },
  { label: t('星期'), placeholder: '1–7' },
])
const defaultCron = ['0', '*/5', '*', '*', '*', '*']

function emptyForm(): JobFormState {
  return {
    name: '',
    description: '',
    groupName: '',
    workingDir: '',
    agentIds: [],
    labelIds: [],
    targetMode: 'nodes',
    executionMode: 'random_one',
    scheduleKind: 'interval',
    resident: false,
    cronParts: [...defaultCron],
    intervalExpr: '5m',
    maxConcurrency: '1',
    timeoutSecs: '300',
    retryEnabled: true,
    retryMaxAttempts: '3',
    retryDelaySecs: '30',
    retryBackoff: 'fixed',
    enabled: true,
  }
}

const form = reactive<JobFormState>(emptyForm())
watch(() => form.resident, (resident) => {
  if (!resident && form.scheduleKind === 'manual') form.scheduleKind = 'interval'
  // 常驻任务默认无限次重启（留空），定时任务默认 3 次。
  if (resident && form.retryMaxAttempts === '3') form.retryMaxAttempts = ''
  if (!resident && !form.retryMaxAttempts.trim()) form.retryMaxAttempts = '3'
})
const saving = ref(false)
const activeTab = ref('basic')
const error = ref<string | null>(null)
const legacyCronExpr = ref('')

const isEditing = computed(() => props.job !== null)

// 从「常驻任务」页新建时表单只支持常驻运行，隐藏“常驻任务”开关。
const residentOnly = computed(() => !isEditing.value && Boolean(props.presetResident))

const groups = ref<JobGroupView[]>([])
const groupsLoading = ref(false)
const groupOptions = computed(() => groups.value.map((group) => group.name))

async function loadGroups() {
  groupsLoading.value = true
  try {
    groups.value = await jobGroupsApi.list()
  } catch {
    groups.value = []
  } finally {
    groupsLoading.value = false
  }
}

const scriptsLoading = ref(false)
const scriptsError = ref<string | null>(null)
const selectedScript = ref<string | null>(null)
const legacyCommand = ref('')
const releasedVersion = ref<GitVersion | null>()
const releasedScripts = ref<string[]>([])
const releasedFiles = ref<string[]>([])
const runtimeId = ref('')
const executionArgs = ref('')
const executionEnv = ref('')
const runtimes = ref<ExecutionRuntimeOption[]>([])
const runtimesLoading = ref(false)
const runtimesError = ref('')
const notifications = ref<NotificationTarget[]>([])
const defaultEvents: NotificationEvent[] = ['started', 'succeeded', 'failed']
const webhooks = ref<WebhookOption[]>([])
const webhooksLoading = ref(false)
const webhooksError = ref('')
const notificationOptions = computed(() => [
  { title: t('任务开始'), value: 'started' },
  { title: t('执行成功'), value: 'succeeded' },
  { title: t('执行失败（含超时）'), value: 'failed' },
])
function entryWebhookOptions(index: number) {
  const chosen = new Set(
    notifications.value
      .filter((other, current) => current !== index && other.webhookId)
      .map(other => other.webhookId),
  )
  const current = notifications.value[index]?.webhookId ?? ''
  return [
    { title: t('不发送通知'), value: '' },
    ...webhooks.value
      .filter(hook => !chosen.has(hook.id))
      .map(hook => ({ title: hook.name, value: hook.id })),
    ...(current && !webhooks.value.some(hook => hook.id === current)
      ? [{ title: webhooksLoading.value || webhooksError.value ? t('已配置的 Webhook') : t('已移除的 Webhook'), value: current }]
      : []),
  ]
}

async function loadWebhooks(job: JobView | null) {
  webhooksLoading.value = true
  webhooksError.value = ''
  webhooks.value = []
  try {
    const [options, defaults] = await Promise.all([
      webhooksApi.options(),
      job ? Promise.resolve(null) : settingsApi.getWebhookDefaults(),
    ])
    webhooks.value = options
    if (!job && defaults) {
      notifications.value = defaults.webhooks.map(target => ({
        webhookId: target.webhookId,
        events: [...target.events],
      }))
    }
  } catch {
    webhooksError.value = t('无法加载 Webhook，保存不会修改原有通知配置。')
  } finally {
    webhooksLoading.value = false
  }
}
const runtimeOptions = computed(() => [
  { title: t('默认（Shell／直接执行发布脚本）'), value: '' },
  ...runtimes.value.map(runtime => ({ title: runtime.name, value: runtime.id })),
  ...(runtimeId.value && !runtimes.value.some(runtime => runtime.id === runtimeId.value)
    ? [{ title: `${runtimeId.value}（未找到）`, value: runtimeId.value }] : []),
])

async function loadRuntimes() {
  runtimesLoading.value = true
  runtimesError.value = ''
  try {
    runtimes.value = await executionRuntimesApi.options()
  } catch (err) {
    runtimes.value = []
    runtimesError.value = err instanceof Error ? err.message : String(err)
  } finally {
    runtimesLoading.value = false
  }
}

const agents = ref<Agent[]>([])
const agentsLoading = ref(false)
const agentsError = ref<string | null>(null)

const agentOptions = computed(() => {
  const options = agents.value.map((agent) => ({
    title: `${agent.name} · ${agent.hostname}${agent.status === 'offline' ? t('（离线）') : ''}${agent.acceptsTasks ? '' : t('（停止接收任务）')}`,
    value: agent.id,
  }))
  const knownIds = new Set(options.map((option) => option.value))
  for (const id of form.agentIds) {
    if (!knownIds.has(id)) options.push({ title: id, value: id })
  }
  return options
})

const targetOptions = computed(() => [
  { title: t('按节点选择'), value: 'nodes' },
  { title: t('按标签选择'), value: 'labels' },
  ...(props.job?.agentIds.length && Object.keys(props.job.labels).length
    ? [{ title: t('同时匹配节点和标签'), value: 'both' }] : []),
])
const executionOptions = computed(() => [
  { title: t('随机一个节点执行'), value: 'random_one' },
  { title: t('全部匹配节点执行'), value: 'all' },
])
const executionHint = computed(() => {
  if (form.executionMode === 'all') return t('每个匹配节点各执行一次；离线或停止接收的节点会排队等待。')
  return t('每次触发时，从在线且接收任务的候选节点中随机选一个执行；候选节点全部离线时定时触发跳过本轮，手动触发直接报错。')
})
const labelOptions = computed(() => {
  const values = new Set(form.labelIds)
  for (const agent of agents.value) {
    for (const pair of Object.entries(agent.labels)) values.add(JSON.stringify(pair))
  }
  return Array.from(values, (value) => {
    const [key, labelValue]: [string, string] = JSON.parse(value)
    return { title: `${key}=${labelValue}`, value }
  }).sort((left, right) => left.title.localeCompare(right.title, 'zh-CN'))
})

async function loadAgents(): Promise<void> {
  agentsLoading.value = true
  agentsError.value = null
  try {
    agents.value = await agentsApi.list()
  } catch (err) {
    agents.value = []
    agentsError.value = err instanceof Error ? err.message : String(err)
  } finally {
    agentsLoading.value = false
  }
}

// 列表不做过滤：直接给出当前发布版本中的全部文件，运行时不参与筛选。
const scriptPaths = computed(() => {
  const paths = [...releasedFiles.value]
  const existing = props.job?.scriptPath
  // 已保存的路径可能来自旧版本发布，先保留在列表里，便于查看当前任务的入口。
  if (existing && !paths.includes(existing)) paths.push(existing)
  return paths
})

const scriptHint = computed(() => {
  if (!selectedScript.value && isEditing.value && legacyCommand.value) {
    return `保留原有命令：${legacyCommand.value}`
  }
  return t('以每次入队时的发布版本为准，创建任务时不锁定版本。')
})

async function loadScripts(): Promise<void> {
  scriptsLoading.value = true
  scriptsError.value = null
  try {
    const data = await scriptsApi.list()
    releasedVersion.value = data.releasedVersion
    releasedScripts.value = data.releasedScripts ?? []
    releasedFiles.value = data.releasedFiles ?? releasedScripts.value
  } catch (err) {
    scriptsError.value = err instanceof Error ? err.message : String(err)
  } finally {
    scriptsLoading.value = false
  }
}

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

const scheduleOptions = computed(() => {
  const options: Array<{ title: string; value: ScheduleKind }> = [
    { title: t('固定间隔'), value: 'interval' },
    { title: t('Cron 表达式'), value: 'cron' },
  ]
  if (props.job?.scheduleKind === 'manual') {
    options.push({ title: t('仅手动触发（原有设置）'), value: 'manual' })
  }
  return options
})
const retryBackoffOptions = computed(() => [
  { title: t('固定间隔'), value: 'fixed' },
  { title: t('指数退避'), value: 'exponential' },
])

watch(
  () => props.modelValue,
  (visible) => {
    if (!visible) return
    error.value = null
    activeTab.value = 'basic'
    const job = props.job
    selectedScript.value = job?.scriptPath ?? null
    releasedVersion.value = undefined
    releasedScripts.value = []
    releasedFiles.value = []
    runtimeId.value = job?.execution?.runtimeId ?? ''
    executionArgs.value = formatArgs(job?.execution?.args)
    executionEnv.value = formatEnv(job?.execution?.env)
    notifications.value = (job?.notification?.webhooks ?? []).map(target => ({
      webhookId: target.webhookId,
      events: [...target.events],
    }))
    legacyCommand.value = job?.command ?? ''
    legacyCronExpr.value = ''
    const defaults = emptyForm()
    if (!job && props.presetResident) {
      // 新建常驻任务：固定常驻运行，最多尝试次数默认留空（无限重试）。
      defaults.resident = true
      defaults.retryMaxAttempts = ''
    }
    if (job?.scheduleKind === 'cron') {
      const parts = job.scheduleExpr.trim().split(/\s+/)
      if (parts.length === 5) defaults.cronParts = ['0', ...parts]
      else if (parts.length === 6) defaults.cronParts = parts
      else legacyCronExpr.value = job.scheduleExpr
    } else if (job?.scheduleKind === 'interval') {
      defaults.intervalExpr = job.scheduleExpr
    }
    Object.assign(
      form,
      defaults,
      job
        ? {
            name: job.name,
            description: job.description,
            groupName: job.groupName ?? '',
            workingDir: job.workingDir ?? '',
            agentIds: [...job.agentIds],
            labelIds: Object.entries(job.labels).map(pair => JSON.stringify(pair)),
            targetMode: Object.keys(job.labels).length ? (job.agentIds.length ? 'both' : 'labels') : 'nodes',
            executionMode: job.executionMode,
            scheduleKind: job.scheduleKind,
            resident: job.resident,
            maxConcurrency: String(job.maxConcurrency),
            timeoutSecs: String(job.timeoutSecs),
            retryEnabled: Boolean(job.retryPolicy),
            // maxAttempts 0 = 无限次，输入框留空展示。
            retryMaxAttempts:
              job.retryPolicy && job.retryPolicy.maxAttempts > 0
                ? String(job.retryPolicy.maxAttempts)
                : '',
            retryDelaySecs: String(job.retryPolicy?.delaySecs ?? 30),
            retryBackoff: job.retryPolicy?.backoff ?? 'fixed',
            enabled: job.enabled,
          }
        : {},
    )
    void loadScripts()
    void loadAgents()
    void loadRuntimes()
    void loadWebhooks(job)
    void loadGroups()
  },
  { immediate: true },
)

function close() {
  if (saving.value) return
  open.value = false
}

async function submit() {
  error.value = null

  const name = form.name.trim()
  if (!name) {
    error.value = t('请填写任务名称')
    return
  }

  // 只允许执行当前发布版本中的脚本；编辑只有命令的旧任务时，未重新选择就保留原命令。
  const scriptPath = selectedScript.value
  const command = scriptPath ? '' : isEditing.value ? legacyCommand.value.trim() : ''
  if (!scriptPath && !command) {
    error.value = t('请选择已发布的脚本')
    return
  }
  if (!runtimeId.value && scriptPath && !releasedScripts.value.includes(scriptPath)
    && (props.job?.scriptPath !== scriptPath || props.job.execution?.runtimeId)) {
    error.value = t('该发布文件需要指定运行时，或选择可直接执行的脚本。')
    return
  }

  let execution: JobExecution | null
  try {
    const env = parseEnv(executionEnv.value)
    execution = runtimeId.value || Object.keys(env).length
      ? { runtimeId: runtimeId.value || null, args: runtimeId.value ? parseArgs(executionArgs.value) : [], env }
      : null
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
    return
  }

  const agentIds = form.targetMode === 'labels' ? [] : form.agentIds
  const labelPairs: [string, string][] = form.targetMode === 'nodes' ? [] : form.labelIds.map(id => JSON.parse(id))
  if (form.targetMode !== 'nodes' && labelPairs.length === 0) {
    error.value = t('请至少选择一个任务匹配标签')
    return
  }
  if (new Set(labelPairs.map(([key]) => key)).size !== labelPairs.length) {
    error.value = t('同一个标签键只能选择一个值')
    return
  }
  if (form.executionMode === 'all' && !agentIds.length && !labelPairs.length) {
    error.value = t('全部执行时至少选择一个节点或标签')
    return
  }

  const maxConcurrency = form.resident ? 1 : Number(form.maxConcurrency)
  if (!Number.isInteger(maxConcurrency) || maxConcurrency < 1) {
    error.value = t('最大并发必须是正整数')
    return
  }

  const timeoutSecs = Number(form.timeoutSecs)
  if (!form.resident && (!Number.isInteger(timeoutSecs) || timeoutSecs < 1)) {
    error.value = t('超时时间必须是正整数')
    return
  }

  let retryPolicy: JobRetryPolicy | null = null
  if (form.retryEnabled) {
    // 留空表示无限次（maxAttempts 0），常驻任务同样适用。
    const rawAttempts = form.retryMaxAttempts.trim()
    const maxAttempts = rawAttempts ? Number(rawAttempts) : 0
    const delaySecs = Number(form.retryDelaySecs)
    if (!Number.isInteger(maxAttempts) || (maxAttempts !== 0 && (maxAttempts < 2 || maxAttempts > 10))) {
      error.value = t('最多尝试次数留空表示无限次，或填写 2–10 的整数')
      return
    }
    if (!Number.isInteger(delaySecs) || delaySecs < 0 || delaySecs > 86400) {
      error.value = t('重试间隔必须是 0–86400 秒的整数')
      return
    }
    retryPolicy = { maxAttempts, delaySecs, backoff: form.retryBackoff }
  }

  let scheduleExpr = ''
  if (!form.resident && form.scheduleKind === 'cron') {
    const parts = form.cronParts.map((part) => part.trim())
    if (!legacyCronExpr.value && parts.some((part) => !part || /\s/.test(part))) {
      error.value = t('请填写 Cron 的全部六段，每段内不能包含空格')
      return
    }
    scheduleExpr = legacyCronExpr.value || parts.join(' ')
  } else if (!form.resident && form.scheduleKind === 'interval') {
    scheduleExpr = form.intervalExpr.trim()
    if (!scheduleExpr) {
      error.value = t('请填写调度间隔')
      return
    }
  }

  if (!webhooksError.value && !webhooksLoading.value) {
    const incomplete = notifications.value.some(
      entry => !entry.webhookId || !entry.events.length,
    )
    if (notifications.value.length && incomplete) {
      error.value = t('每个通知须选择回调渠道和至少一个通知事件，或移除该通知')
      return
    }
    const duplicates = notifications.value.some(
      (entry, index) => notifications.value.findIndex(other => other.webhookId === entry.webhookId) !== index,
    )
    if (duplicates) {
      error.value = t('同一个回调不能重复添加')
      return
    }
  }

  const payload = {
    name,
    description: form.description.trim(),
    command: command ?? '',
    execution,
    notification: webhooksError.value || webhooksLoading.value ? undefined : notifications.value.length
      ? { webhooks: notifications.value.map(target => ({ webhookId: target.webhookId, events: [...target.events] })) }
      : null,
    groupName: (form.groupName ?? '').trim(),
    scriptPath,
    workingDir: form.workingDir.trim(),
    agentIds,
    executionMode: form.executionMode,
    scheduleKind: form.resident ? 'manual' : form.scheduleKind,
    scheduleExpr: form.resident ? '' : scheduleExpr,
    resident: form.resident,
    enabled: form.enabled,
    retryPolicy,
    maxConcurrency,
    timeoutSecs,
    labels: Object.fromEntries(labelPairs),
  }

  saving.value = true
  try {
    const saved = props.job
      ? await jobsApi.update(props.job.id, payload)
      : await jobsApi.create(payload)
    emit('saved', saved)
    open.value = false
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}
</script>
