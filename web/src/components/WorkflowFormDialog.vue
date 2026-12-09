<template>
  <v-dialog v-model="open" max-width="760" :fullscreen="xs" :persistent="saving" scrollable aria-labelledby="workflow-form-title">
    <v-card>
      <v-card-title class="d-flex align-center ga-3 pt-5 px-6">
        <v-icon :icon="workflow ? 'mdi-pencil-outline' : 'mdi-plus-circle-outline'" color="primary" />
        <span id="workflow-form-title">{{ workflow ? $t('编辑工作流') : $t('新建工作流') }}</span>
      </v-card-title>
      <v-card-text class="px-4 px-sm-6 break-anywhere">
        <v-alert v-if="error" type="error" variant="tonal" density="compact" class="mb-4">{{ error }}</v-alert>

        <v-tabs v-model="activeTab" color="primary" grow class="mb-3">
          <v-tab value="basic">{{ $t('基本') }}</v-tab>
          <v-tab value="steps">{{ $t('工作流步骤') }}{{ steps.length ? `（${steps.length}）` : '' }}</v-tab>
          <v-tab value="notifications">{{ $t('回调通知') }}</v-tab>
        </v-tabs>

        <!-- `tabbed-window` keeps the first field's floating label clear of the
             window's top clip; see main.css. -->
        <v-window v-model="activeTab" :touch="false" class="tabbed-window">
          <v-window-item value="basic">
        <v-row dense>
          <v-col cols="12"><v-text-field v-model="name" :label="$t('工作流名称')" maxlength="120" autofocus /></v-col>
          <v-col cols="12"><v-text-field v-model="description" :label="$t('描述（可选）')" /></v-col>
          <v-col cols="12" sm="6"><v-select v-model="scheduleKind" :items="scheduleOptions" :label="$t('启动方式')" /></v-col>
          <v-col v-if="scheduleKind !== 'manual'" cols="12" sm="6">
            <v-text-field v-model="scheduleExpr" :label="scheduleKind === 'cron' ? $t('Cron 表达式（UTC）') : $t('执行间隔')"
              :placeholder="scheduleKind === 'cron' ? '0 0 2 * * *' : '5m'"
              :hint="scheduleKind === 'cron' ? $t('支持 5 或 6 段 Cron') : $t('例如 30s、5m、2h、1d')" persistent-hint />
          </v-col>
          <v-col cols="12" class="mt-2">
            <v-switch v-model="enabled" color="primary" :label="$t('启用工作流')" density="compact" hide-details />
          </v-col>
        </v-row>
          </v-window-item>

          <v-window-item value="steps">
            <v-row dense>
              <v-col cols="12" class="d-flex align-center justify-space-between mb-2">
                <div>
                  <div class="text-subtitle-1">{{ $t('工作流步骤') }}</div>
                  <div class="text-caption text-medium-emphasis">{{ $t('步骤按依赖编排：一个步骤的前置步骤全部成功后才会排入执行，没有前置步骤的步骤同时开始。') }}</div>
                </div>
                <v-btn prepend-icon="mdi-plus" variant="tonal" @click="addStep">{{ $t('添加步骤') }}</v-btn>
              </v-col>
              <v-col v-if="graphError" cols="12">
                <v-alert type="warning" variant="tonal" density="compact">{{ graphError }}</v-alert>
              </v-col>
              <v-col v-if="steps.length > 1" cols="12">
                <div class="text-caption text-medium-emphasis mb-1">{{ $t('执行顺序预览') }}</div>
                <div class="d-flex flex-wrap align-center ga-1">
                  <template v-for="(layer, layerIndex) in executionLayers" :key="layerIndex">
                    <v-icon v-if="layerIndex > 0" icon="mdi-arrow-right" size="14" />
                    <template v-for="(step, stepIndex) in layer" :key="step.id">
                      <span v-if="stepIndex > 0" class="text-caption text-medium-emphasis">∥</span>
                      <v-chip size="small" variant="tonal">{{ stepLabel(step) }}</v-chip>
                    </template>
                  </template>
                </div>
              </v-col>
          <v-col v-for="(step, index) in steps" :key="step.id" cols="12">
            <v-card variant="outlined" class="pa-3 pa-sm-4">
              <div class="d-flex align-center ga-2 mb-2">
                <v-btn class="step-toggle flex-grow-1" variant="text" :aria-expanded="expandedStepIds.has(step.id!)"
                  :aria-label="`${expandedStepIds.has(step.id!) ? '折叠' : '展开'}步骤 ${index + 1}：${step.name || '未命名步骤'}`"
                  @click="toggleStep(step.id!)">
                  <v-icon :icon="expandedStepIds.has(step.id!) ? 'mdi-chevron-down' : 'mdi-chevron-right'" />
                  <v-chip size="small" color="primary" variant="tonal">{{ index + 1 }}</v-chip>
                  <span class="step-summary text-truncate">
                    <span class="d-block text-body-2">{{ step.name || '未命名步骤' }}</span>
                    <span class="d-block text-caption text-medium-emphasis">{{ stepSummary(step) }}</span>
                  </span>
                </v-btn>
                <v-spacer />
                <v-btn icon="mdi-delete-outline" size="small" variant="text" color="error"
                  :aria-label="`删除步骤 ${index + 1}`" @click="removeStep(index)" />
              </div>
              <v-expand-transition>
                <v-row v-if="expandedStepIds.has(step.id!)" dense class="mt-2">
                <v-col cols="12" sm="6">
                  <v-text-field v-model="step.name" :label="$t('步骤名称')" maxlength="120" hide-details="auto" />
                </v-col>
                <v-col cols="12" sm="6">
                  <v-select v-model="step.execution.runtimeId" :items="runtimeOptions" :label="$t('执行运行时')"
                    :hint="$t('运行时决定用哪个程序加载发布文件；参数与环境变量都挂在运行时上。')" persistent-hint />
                  <div v-if="!runtimesLoading && !runtimes.length" class="text-caption text-error mt-1">
                    {{ $t('还没有配置执行运行时，请先到设置页添加。') }}
                  </div>
                </v-col>
                <v-col cols="12">
                  <v-autocomplete :model-value="step.dependsOn" :items="dependencyOptions(step)" multiple chips
                    closable-chips :label="$t('前置步骤')" clearable
                    :hint="$t('等所选步骤全部成功后执行；留空表示工作流开始时就执行。')"
                    persistent-hint :no-data-text="$t('没有其他步骤可作为前置')"
                    @update:model-value="setStepDependsOn(step, $event)" />
                </v-col>
                <v-col cols="12" sm="6">
                  <v-text-field v-model.number="step.timeoutSecs" type="number" min="1" max="86400" :label="$t('超时秒数')" />
                </v-col>
                <v-col cols="12" sm="6">
                  <v-text-field v-model.number="step.maxConcurrency" type="number" min="1" :label="$t('最大并发数')" />
                </v-col>
                <v-col cols="12">
                  <v-switch :model-value="!!step.retryPolicy" color="primary" density="compact" hide-details
                    :label="$t('失败自动重试')" @update:model-value="setStepRetry(step, $event)" />
                  <div class="text-caption text-medium-emphasis">{{ $t('失败或超时后重新执行本步骤；重试未成功前，依赖它的步骤保持等待。') }}</div>
                </v-col>
                <template v-if="step.retryPolicy">
                  <v-col cols="12" sm="4">
                    <v-text-field v-model.number="step.retryPolicy.maxAttempts" type="number" min="2" max="10"
                      :label="$t('最多尝试次数（含首次）')" hide-details="auto" />
                  </v-col>
                  <v-col cols="12" sm="4">
                    <v-text-field v-model.number="step.retryPolicy.delaySecs" type="number" min="0" max="86400"
                      :label="$t('重试间隔（秒）')" hide-details="auto" />
                  </v-col>
                  <v-col cols="12" sm="4">
                    <v-select v-model="step.retryPolicy.backoff" :items="retryBackoffOptions" :label="$t('退避方式')"
                      hide-details="auto" />
                  </v-col>
                </template>
                <v-col cols="12" sm="6">
                  <v-select v-model="step.executionMode" :items="executionOptions" :label="$t('执行方式')"
                    :hint="$t('每个步骤只执行一次；不能选择全部节点执行。')" persistent-hint />
                </v-col>
                <v-col cols="12">
                  <v-autocomplete :model-value="step.agentIds" :items="nodeOptions(step)" multiple chips
                    closable-chips clearable :loading="agentsLoading" :disabled="agentsLoading"
                    :label="$t('候选节点')" :hint="$t('只在这些节点上执行；留空表示所有满足匹配标签的节点。与匹配标签同时设置时须同时满足。')"
                    persistent-hint :no-data-text="$t('尚未上报执行节点')"
                    @update:model-value="setStepAgents(step, $event)" />
                </v-col>
                <v-col cols="12">
                  <v-autocomplete :model-value="stepLabelValues(step)" :items="labelOptions(step)"
                    :loading="agentsLoading" :disabled="agentsLoading" multiple chips closable-chips
                    :label="$t('任务匹配标签')" :hint="$t('节点必须匹配所有所选标签；与候选执行节点同时设置时须同时满足。')"
                    persistent-hint :no-data-text="$t('节点尚未上报任务匹配标签')"
                    @update:model-value="setStepLabels(step, $event)" />
                  <div v-if="agentsError" class="text-caption text-error mt-1">{{ agentsError }}</div>
                </v-col>
                <v-col cols="12">
                  <ScriptPathPicker v-model="step.scriptPath" :paths="scriptPaths(step)" :loading="scriptsLoading"
                    :hint="$t('从已发布版本选择要执行的脚本；步骤会在入队时绑定当前发布版本。')"
                    :empty-text="$t('还没有已发布脚本，请先到脚本管理中提交并发布脚本。')" />
                </v-col>
                <v-col v-if="!step.scriptPath" cols="12">
                  <v-text-field v-model="step.command" :label="$t('命令（兼容已有命令步骤）')"
                    :hint="$t('新建步骤建议选择已发布脚本。')" persistent-hint />
                </v-col>
                <v-col cols="12">
                  <v-text-field v-model="stepArgs[index]" :label="$t('运行参数')"
                    :hint="$t('以空格分隔；包含空格的参数请使用引号。')" persistent-hint />
                </v-col>
                <v-col cols="12">
                  <v-textarea v-model="stepEnv[index]" :label="$t('环境变量（可选）')" rows="2" auto-grow
                    :hint="$t('每行一个 NAME=value；敏感变量不会包含在工作流备份中。')" persistent-hint />
                </v-col>
                </v-row>
              </v-expand-transition>
            </v-card>
          </v-col>
          <v-col v-if="!steps.length" cols="12">
            <div class="empty-hint">{{ $t('至少添加一个步骤。') }}</div>
          </v-col>
            </v-row>
          </v-window-item>

          <v-window-item value="notifications">
            <v-row dense>
              <v-col v-for="(entry, index) in notifications" :key="index" cols="12">
                <div class="d-flex align-start ga-2">
                  <v-select v-model="entry.webhookId"
                    :items="entryWebhookOptions(index)"
                    :label="notifications.length > 1 ? `${$t('工作流回调通知')} ${index + 1}` : $t('工作流回调通知')"
                    :loading="webhooksLoading" :disabled="webhooksLoading || !!webhooksError"
                    :error-messages="webhooksError ? [webhooksError] : []" hide-details="auto"
                    class="flex-grow-1" />
                  <v-select v-model="entry.events" :items="notificationOptions" :label="$t('通知事件')"
                    multiple chips :disabled="webhooksLoading || !!webhooksError"
                    hide-details="auto" class="flex-grow-1" />
                  <v-btn icon="mdi-close" variant="text" size="small" :aria-label="$t('移除此通知')"
                    :title="$t('移除此通知')" :disabled="webhooksLoading || !!webhooksError"
                    class="mt-1" @click="notifications.splice(index, 1)" />
                </div>
              </v-col>
              <v-col cols="12">
                <v-btn variant="tonal" prepend-icon="mdi-plus"
                  :disabled="webhooksLoading || !!webhooksError"
                  @click="notifications.push({ webhookId: '', events: [...defaultEvents] })">
                  {{ $t('添加通知') }}
                </v-btn>
              </v-col>
              <v-col cols="12">
                <div class="text-caption text-medium-emphasis">{{ $t('开始通知在首个步骤启动时发送；失败包含步骤失败和超时。') }}</div>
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
        <v-btn variant="text" :disabled="saving" @click="open = false">{{ $t('取消') }}</v-btn>
        <v-btn color="primary" :loading="saving" @click="submit">
          {{ workflow ? '保存修改' : '创建工作流' }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, ref, watch , ComputedRef} from 'vue'
import { useDisplay } from 'vuetify'

import { executionRuntimesApi } from '@/api/executionRuntimes'
import { agentsApi, scriptsApi, workflowsApi } from '@/api'
import { settingsApi } from '@/api/settings'
import { webhooksApi } from '@/api/webhooks'
import ScriptPathPicker from '@/components/ScriptPathPicker.vue'
import { formatArgs, formatEnv, parseArgs, parseEnv } from '@/utils/executionOptions'
import { dependencyLabels, orderedSteps, stepLayers } from '@/utils/workflowGraph'
import type { Agent, ExecutionRuntimeOption, JobExecution, JobExecutionMode, NotificationEvent, NotificationTarget, SaveWorkflowInput, WebhookDefaults, WebhookOption, WorkflowStep, WorkflowView } from '@/types'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
type EditableStep = Omit<WorkflowStep, 'id' | 'execution'> & { id: string; execution: JobExecution }

const props = defineProps<{ modelValue: boolean; workflow: WorkflowView | null }>()
const emit = defineEmits<{ (event: 'update:modelValue', value: boolean): void; (event: 'saved'): void }>()
const { xs } = useDisplay()

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})
const name = ref('')
const description = ref('')
const scheduleKind = ref<'cron' | 'interval' | 'manual'>('interval')
const scheduleExpr = ref('5m')
const enabled = ref(true)
const notifications = ref<NotificationTarget[]>([])
const defaultEvents: NotificationEvent[] = ['started', 'succeeded', 'failed']
const notificationDefaults = ref<WebhookDefaults>({ webhooks: [] })
const steps = ref<EditableStep[]>([])
const stepArgs = ref<string[]>([])
const stepEnv = ref<string[]>([])
const expandedStepIds = ref<Set<string>>(new Set())
const releasedFiles = ref<string[]>([])
const scriptsLoading = ref(false)
const runtimes = ref<ExecutionRuntimeOption[]>([])
const runtimesLoading = ref(false)
const agents = ref<Agent[]>([])
const agentsLoading = ref(false)
const agentsError = ref('')
const webhooks = ref<WebhookOption[]>([])
const webhooksLoading = ref(false)
const webhooksError = ref('')
const saving = ref(false)
const activeTab = ref('basic')
const error = ref('')

const scheduleOptions = computed(() => {
  const options = [
  { title: t('固定间隔'), value: 'interval' },
  { title: t('Cron 表达式'), value: 'cron' },
  ]
  if (props.workflow?.scheduleKind === 'manual') {
    options.push({ title: t('仅手动触发（原有设置）'), value: 'manual' })
  }
  return options
})
const runtimeOptions = computed(() =>
  runtimes.value.map((runtime) => ({ title: runtime.name, value: runtime.id })),
)
const executionOptions: ComputedRef<Array<{ title: string; value: JobExecutionMode }>> = computed(() => [
  { title: t('随机一个节点执行'), value: 'random_one' },
])
const notificationOptions: ComputedRef<Array<{ title: string; value: NotificationEvent }>> = computed(() => [
  { title: t('步骤开始'), value: 'started' },
  { title: t('执行成功'), value: 'succeeded' },
  { title: t('执行失败（含超时）'), value: 'failed' },
])
const retryBackoffOptions = computed(() => [
  { title: t('固定间隔'), value: 'fixed' },
  { title: t('指数退避'), value: 'exponential' },
])

function setStepRetry(step: EditableStep, enabled: boolean | null) {
  step.retryPolicy = enabled
    ? { maxAttempts: 3, delaySecs: 30, backoff: 'fixed' }
    : null
}

function blankStep(): EditableStep {
  return {
    id: crypto.randomUUID(), name: '', description: '', command: '', scriptPath: null, workingDir: null,
    executionMode: 'random_one', maxConcurrency: 1, timeoutSecs: 300, labels: {}, agentIds: [],
    execution: { runtimeId: null, args: [], env: {} },
    retryPolicy: null, dependsOn: [],
  }
}

const executionLayers = computed(() => stepLayers(steps.value) ?? [])
const graphError = computed(() => (stepLayers(steps.value) ? '' : t('步骤依赖形成了循环，请调整前置步骤后再保存。')))

function stepLabel(step: EditableStep) {
  return step.name.trim() || t('未命名步骤')
}

function stepSummary(step: EditableStep) {
  const prerequisites = dependencyLabels(step, steps.value, stepLabel)
  const parts = [prerequisites.length ? `前置：${prerequisites.join('、')}` : t('入口步骤')]
  if (step.agentIds.length) parts.push(`指定 ${step.agentIds.length} 个节点`)
  parts.push(step.scriptPath || step.command || t('尚未选择脚本'))
  return parts.join(' · ')
}

/** Candidate nodes: every reported agent, plus pins whose agent has gone away. */
function nodeOptions(step: EditableStep) {
  const options = agents.value.map((agent) => ({ title: `${agent.name} · ${agent.hostname}`, value: agent.id }))
  const known = new Set(options.map((option) => option.value))
  for (const id of step.agentIds) {
    if (!known.has(id)) options.push({ title: t('已移除的节点'), value: id })
  }
  return options
}

function setStepAgents(step: EditableStep, values: unknown) {
  step.agentIds = Array.isArray(values)
    ? values.filter((value): value is string => typeof value === 'string')
    : []
}

function dependencyOptions(step: EditableStep) {
  return steps.value
    .filter((candidate) => candidate.id !== step.id)
    .map((candidate) => ({ title: stepLabel(candidate), value: candidate.id }))
}

function setStepDependsOn(step: EditableStep, values: unknown) {
  step.dependsOn = Array.isArray(values)
    ? values.filter((value): value is string => typeof value === 'string' && value !== step.id)
    : []
}

function toggleStep(id: string) {
  const expanded = new Set(expandedStepIds.value)
  if (expanded.has(id)) expanded.delete(id)
  else expanded.add(id)
  expandedStepIds.value = expanded
}

function labelOptions(step: EditableStep) {
  const values = new Set<string>()
  for (const [key, value] of Object.entries(step.labels)) values.add(JSON.stringify([key, value]))
  for (const agent of agents.value) {
    for (const pair of Object.entries(agent.labels)) values.add(JSON.stringify(pair))
  }
  return Array.from(values, (value) => {
    const [key, labelValue] = JSON.parse(value) as [string, string]
    return { title: `${key}=${labelValue}`, value }
  }).sort((left, right) => left.title.localeCompare(right.title, 'zh-CN'))
}

function stepLabelValues(step: EditableStep) {
  return Object.entries(step.labels).map(([key, value]) => JSON.stringify([key, value]))
}

function setStepLabels(step: EditableStep, values: unknown) {
  const labels: Record<string, string> = {}
  if (Array.isArray(values)) {
    for (const value of values) {
      if (typeof value !== 'string') continue
      const [key, labelValue] = JSON.parse(value) as [string, string]
      labels[key] = labelValue
    }
  }
  step.labels = labels
}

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
      .filter(webhook => !chosen.has(webhook.id))
      .map(webhook => ({ title: webhook.name, value: webhook.id })),
    ...(current && !webhooks.value.some((webhook) => webhook.id === current)
      ? [{ title: webhooksError.value ? t('已配置的 Webhook') : t('已移除的 Webhook'), value: current }]
      : []),
  ]
}

// 运行时决定怎么加载文件，所以每个步骤都能选发布版本里的任意文件。
function scriptPaths(step: EditableStep): string[] {
  const paths = releasedFiles.value
  return step.scriptPath && !paths.includes(step.scriptPath) ? [...paths, step.scriptPath] : paths
}

function addStep() {
  steps.value.push(blankStep())
  stepArgs.value.push('')
  stepEnv.value.push('')
}

function removeStep(index: number) {
  const removed = steps.value[index]
  if (!removed) return
  const expanded = new Set(expandedStepIds.value)
  expanded.delete(removed.id)
  expandedStepIds.value = expanded
  steps.value.splice(index, 1)
  stepArgs.value.splice(index, 1)
  stepEnv.value.splice(index, 1)
  // A dangling prerequisite would block its dependents forever, so drop the
  // edge together with the step.
  for (const step of steps.value) {
    step.dependsOn = step.dependsOn.filter((id) => id !== removed.id)
  }
}

async function loadOptions(workflow: WorkflowView | null) {
  scriptsLoading.value = true
  runtimesLoading.value = true
  agentsLoading.value = true
  webhooksLoading.value = true
  const [scriptResult, runtimeResult, agentsResult, webhooksResult, defaultsResult] = await Promise.allSettled([
    scriptsApi.list(), executionRuntimesApi.options(), agentsApi.list(), webhooksApi.options(),
    settingsApi.getWebhookDefaults(),
  ])
  if (scriptResult.status === 'fulfilled') {
    releasedFiles.value = scriptResult.value.releasedFiles ?? []
  } else {
    error.value = scriptResult.reason instanceof Error ? scriptResult.reason.message : String(scriptResult.reason)
  }
  if (runtimeResult.status === 'fulfilled') runtimes.value = runtimeResult.value
  if (agentsResult.status === 'fulfilled') agents.value = agentsResult.value
  else agentsError.value = agentsResult.reason instanceof Error ? agentsResult.reason.message : String(agentsResult.reason)
  if (webhooksResult.status === 'fulfilled') webhooks.value = webhooksResult.value
  else webhooksError.value = t('无法加载 Webhook，保存不会修改原有通知配置。')
  if (defaultsResult.status === 'fulfilled') {
    notificationDefaults.value = defaultsResult.value
    if (!workflow) {
      notifications.value = defaultsResult.value.webhooks.map(target => ({
        webhookId: target.webhookId,
        events: [...target.events],
      }))
    }
  }
  scriptsLoading.value = false
  runtimesLoading.value = false
  agentsLoading.value = false
  webhooksLoading.value = false
}

watch(() => props.modelValue, async (visible) => {
  if (!visible) return
  error.value = ''
  activeTab.value = 'basic'
  expandedStepIds.value = new Set()
  agentsError.value = ''
  webhooksError.value = ''
  agents.value = []
  webhooks.value = []
  const workflow = props.workflow
  name.value = workflow?.name ?? ''
  description.value = workflow?.description ?? ''
  scheduleKind.value = workflow?.scheduleKind ?? 'interval'
  scheduleExpr.value = workflow?.scheduleExpr ?? '5m'
  enabled.value = workflow?.enabled ?? true
  notifications.value = (workflow?.notification?.webhooks ?? []).map(target => ({
    webhookId: target.webhookId,
    events: [...target.events],
  }))
  steps.value = (workflow?.steps ?? []).map((step) => ({
    ...step,
    retryPolicy: step.retryPolicy ?? null,
    agentIds: [...(step.agentIds ?? [])],
    dependsOn: [...(step.dependsOn ?? [])],
    execution: step.execution ? { ...step.execution, env: { ...step.execution.env }, args: [...step.execution.args] }
      : { runtimeId: null, args: [], env: {} },
  }))
  stepArgs.value = steps.value.map((step) => formatArgs(step.execution?.args))
  stepEnv.value = steps.value.map((step) => formatEnv(step.execution?.env))
  await loadOptions(workflow)
}, { immediate: true })

async function submit() {
  error.value = ''
  if (!name.value.trim()) {
    error.value = t('请填写工作流名称')
    activeTab.value = 'basic'
    return
  }
  if (!steps.value.length) {
    error.value = t('至少添加一个步骤')
    activeTab.value = 'steps'
    return
  }
  let payloadSteps: SaveWorkflowInput['steps']
  try {
    // Send steps in dependency order so the server stores a top-down position
    // the list view can reuse; the editor order only drives error messages.
    const ordered = orderedSteps(steps.value)
    if (!ordered) throw new Error(t('步骤依赖形成了循环，请调整前置步骤后再保存。'))
    const editorIndex = new Map(steps.value.map((step, index) => [step.id, index]))
    const knownIds = new Set(steps.value.map((step) => step.id))
    payloadSteps = ordered.map((step) => {
      const index = editorIndex.get(step.id) ?? 0
      const execution = step.execution ?? { runtimeId: null, args: [], env: {} }
      const args = parseArgs(stepArgs.value[index] ?? '')
      const env = parseEnv(stepEnv.value[index] ?? '')
      if (!step.name.trim()) throw new Error(`请填写第 ${index + 1} 步的名称。`)
      if (!step.scriptPath && !step.command.trim()) throw new Error(`第 ${index + 1} 步需要选择脚本。`)
      // 停用的工作流可以先留着未选运行时的旧步骤，服务端同样放行。
      if (!execution.runtimeId && enabled.value) {
        throw new Error(`第 ${index + 1} 步需要选择执行运行时。`)
      }
      if (step.dependsOn.some((id) => !knownIds.has(id))) {
        throw new Error(`第 ${index + 1} 步的前置步骤已不存在，请重新选择。`)
      }
      if (step.retryPolicy) {
        const { maxAttempts, delaySecs } = step.retryPolicy
        if (!Number.isInteger(maxAttempts) || maxAttempts < 2 || maxAttempts > 10) {
          throw new Error(`第 ${index + 1} 步的最多尝试次数必须是 2–10 的整数。`)
        }
        if (!Number.isInteger(delaySecs) || delaySecs < 0 || delaySecs > 86400) {
          throw new Error(`第 ${index + 1} 步的重试间隔必须是 0–86400 秒的整数。`)
        }
      }
      return {
        ...step,
        name: step.name.trim(),
        execution: execution.runtimeId ? { runtimeId: execution.runtimeId, args, env } : null,
      }
    })
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
    activeTab.value = 'steps'
    return
  }
  if (notifications.value.length) {
    const incomplete = notifications.value.some(
      entry => !entry.webhookId || !entry.events.length,
    )
    const duplicates = notifications.value.some(
      (entry, index) => notifications.value.findIndex(other => other.webhookId === entry.webhookId) !== index,
    )
    if (incomplete) {
      error.value = t('每个通知须选择回调渠道和至少一个通知事件，或移除该通知。')
      activeTab.value = 'notifications'
      return
    }
    if (duplicates) {
      error.value = t('同一个回调不能重复添加')
      activeTab.value = 'notifications'
      return
    }
  }
  const payload: SaveWorkflowInput = {
    name: name.value.trim(),
    description: description.value.trim(),
    scheduleKind: scheduleKind.value,
    scheduleExpr: scheduleKind.value === 'manual' ? '' : scheduleExpr.value.trim(),
    enabled: enabled.value,
    notification: notifications.value.length
      ? { webhooks: notifications.value.map(target => ({ webhookId: target.webhookId, events: [...target.events] })) }
      : null,
    steps: payloadSteps,
  }
  saving.value = true
  try {
    if (props.workflow) await workflowsApi.update(props.workflow.id, payload)
    else await workflowsApi.create(payload)
    emit('saved')
    open.value = false
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}
</script>
