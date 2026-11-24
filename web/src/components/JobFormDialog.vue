<template>
  <v-dialog v-model="open" max-width="760" :persistent="saving">
    <v-card>
      <v-card-title class="d-flex align-center ga-3 pt-5 px-6">
        <v-icon
          :icon="isEditing ? 'mdi-pencil-outline' : 'mdi-plus-circle-outline'"
          color="primary"
        />
        <span>{{ isEditing ? '编辑任务' : '新建任务' }}</span>
      </v-card-title>

      <v-card-text class="px-6">
        <v-alert
          v-if="error"
          type="error"
          variant="tonal"
          density="compact"
          class="mb-4"
        >
          {{ error }}
        </v-alert>

        <v-row dense>
          <v-col cols="12" md="6">
            <v-text-field
              v-model="form.name"
              label="任务名称"
              placeholder="例如 nightly-report"
              hide-details="auto"
            />
          </v-col>
          <v-col cols="12" md="6">
            <v-select
              v-model="form.agentIds"
              :items="agentOptions"
              :loading="agentsLoading"
              :disabled="agentsLoading"
              multiple
              chips
              closable-chips
              item-title="title"
              item-value="value"
              label="执行节点（可选）"
              :hint="agentHint"
              persistent-hint
              no-data-text="还没有注册的执行节点"
            />
            <div v-if="agentsError" class="text-caption text-error mt-1">{{ agentsError }}</div>
          </v-col>

          <v-col cols="12">
            <v-text-field v-model="form.description" label="描述（可选）" hide-details="auto" />
          </v-col>

          <v-col cols="12">
            <v-select
              v-model="selectedScript"
              :items="scriptOptions"
              :loading="scriptsLoading"
              :disabled="scriptsLoading"
              item-title="title"
              item-value="value"
              label="执行脚本"
              placeholder="选择脚本目录中的脚本"
              :hint="scriptHint"
              persistent-hint
              no-data-text="脚本目录中还没有脚本"
            />
            <div v-if="scriptsError" class="text-caption text-error mt-1">{{ scriptsError }}</div>
            <div
              v-else-if="!scriptsLoading && !scripts.length && !(isEditing && legacyCommand)"
              class="text-caption text-medium-emphasis mt-1"
            >
              脚本目录中还没有脚本，请先到
              <router-link to="/scripts" class="text-primary">脚本管理</router-link>
              创建。
            </div>
          </v-col>

          <v-col cols="12" md="6">
            <v-text-field
              v-model="form.workingDir"
              label="工作目录（可选）"
              placeholder="/srv/app"
              hide-details="auto"
            />
          </v-col>

          <v-col cols="12" md="6">
            <v-select
              v-model="form.scheduleKind"
              :items="scheduleOptions"
              item-title="title"
              item-value="value"
              label="调度方式"
              hide-details="auto"
            />
          </v-col>

          <v-col v-if="form.scheduleKind === 'cron'" cols="12">
            <div class="text-body-2 font-weight-medium mb-2">Cron 表达式（UTC）</div>
            <template v-if="legacyCronExpr">
              <div class="text-caption text-medium-emphasis mb-2">
                当前任务使用非六段语法，保存时将保留 <code>{{ legacyCronExpr }}</code>。
              </div>
              <v-btn size="small" variant="tonal" @click="legacyCronExpr = ''">改为六段</v-btn>
            </template>
            <template v-else>
              <v-row dense>
                <v-col v-for="(field, index) in cronFields" :key="field.label" cols="4" sm="2">
                  <v-text-field
                    v-model="form.cronParts[index]"
                    :label="field.label"
                    :placeholder="field.placeholder"
                    class="mono"
                    hide-details
                  />
                </v-col>
              </v-row>
              <div class="text-caption text-medium-emphasis mt-2">
                <code>*</code> 表示任意值；星期为 1–7（周日到周六）。
                例如 <code>0 */5 * * * *</code> 表示每 5 分钟触发。
              </div>
            </template>
          </v-col>

          <v-col v-else-if="form.scheduleKind === 'interval'" cols="12">
            <v-text-field
              v-model="form.intervalExpr"
              label="间隔"
              hint="例如 30s、5m、2h、1d"
              placeholder="5m"
              persistent-hint
            />
          </v-col>

          <v-col cols="6" md="3">
            <v-text-field
              v-model="form.maxConcurrency"
              type="number"
              min="1"
              label="最大并发"
              hide-details="auto"
            />
          </v-col>
          <v-col cols="6" md="3">
            <v-text-field
              v-model="form.timeoutSecs"
              type="number"
              min="1"
              label="超时（秒）"
              hide-details="auto"
            />
          </v-col>

          <v-col cols="12">
            <v-switch
              v-model="form.enabled"
              color="primary"
              label="启用任务"
              density="compact"
              hide-details
            />
          </v-col>
        </v-row>
      </v-card-text>

      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="saving" @click="close">取消</v-btn>
        <v-btn color="primary" :loading="saving" @click="submit">
          {{ isEditing ? '保存修改' : '创建任务' }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'

import { agentsApi, jobsApi, scriptsApi } from '@/api'
import type { Agent, JobView, ScheduleKind, ScriptSummary } from '@/types'

const props = defineProps<{
  modelValue: boolean
  job: JobView | null
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
  (event: 'saved'): void
}>()

interface JobFormState {
  name: string
  description: string
  workingDir: string
  agentIds: string[]
  scheduleKind: ScheduleKind
  cronParts: string[]
  intervalExpr: string
  maxConcurrency: string
  timeoutSecs: string
  enabled: boolean
}

const cronFields = [
  { label: '秒', placeholder: '0–59' },
  { label: '分', placeholder: '0–59' },
  { label: '时', placeholder: '0–23' },
  { label: '日', placeholder: '1–31' },
  { label: '月', placeholder: '1–12' },
  { label: '星期', placeholder: '1–7' },
]
const defaultCron = ['0', '*/5', '*', '*', '*', '*']

function emptyForm(): JobFormState {
  return {
    name: '',
    description: '',
    workingDir: '',
    agentIds: [],
    scheduleKind: 'interval',
    cronParts: [...defaultCron],
    intervalExpr: '5m',
    maxConcurrency: '1',
    timeoutSecs: '300',
    enabled: true,
  }
}

const form = reactive<JobFormState>(emptyForm())
const saving = ref(false)
const error = ref<string | null>(null)
const legacyCronExpr = ref('')

const isEditing = computed(() => props.job !== null)

const scripts = ref<ScriptSummary[]>([])
const scriptsDir = ref('')
const scriptsLoading = ref(false)
const scriptsError = ref<string | null>(null)
const selectedScript = ref<string | null>(null)
const legacyCommand = ref('')

const agents = ref<Agent[]>([])
const agentsLoading = ref(false)
const agentsError = ref<string | null>(null)

const agentOptions = computed(() => {
  const options = agents.value.map((agent) => ({
    title: `${agent.name} · ${agent.hostname}${agent.status === 'offline' ? '（离线）' : ''}`,
    value: agent.id,
  }))
  const knownIds = new Set(options.map((option) => option.value))
  for (const id of form.agentIds) {
    if (!knownIds.has(id)) options.push({ title: id, value: id })
  }
  return options
})

const agentHint = computed(() => {
  const hint = '留空为自动分配；多选时每次仅由其中一个节点领取。'
  return Object.keys(props.job?.labels ?? {}).length ? `${hint}原有标签要求仍生效。` : hint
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

const scriptOptions = computed(() =>
  scripts.value.map((script) => ({ title: script.name, value: script.name })),
)

function scriptPath(name: string): string {
  return `${scriptsDir.value.replace(/[\\/]+$/, '')}/${name}`
}

function scriptCommand(name: string): string | null {
  const path = scriptPath(name)
  if (/^(?:[a-z]:[\\/]|\\\\)/i.test(path)) {
    // cmd.exe expands some characters even inside double quotes.
    if (/["%!^&|<>\r\n]/.test(path)) return null
    return /\s/.test(path) ? `"${path}"` : path
  }
  return /^[a-zA-Z0-9_./-]+$/.test(path) ? path : `'${path.replace(/'/g, "'\\''")}'`
}

const scriptHint = computed(() => {
  if (selectedScript.value) {
    return `将在 Agent 上执行：${scriptPath(selectedScript.value)}`
  }
  if (isEditing.value && legacyCommand.value) {
    return `保留原有命令：${legacyCommand.value}`
  }
  return scriptsDir.value ? `脚本来自 ${scriptsDir.value}` : '从脚本目录中选择一个脚本'
})

async function loadScripts(jobCommand: string): Promise<void> {
  scriptsLoading.value = true
  scriptsError.value = null
  try {
    const data = await scriptsApi.list()
    scripts.value = data.items
    scriptsDir.value = data.dir
    if (jobCommand) {
      const command = jobCommand.trim()
      selectedScript.value = data.items.find((script) =>
        scriptCommand(script.name) === command || scriptPath(script.name) === command,
      )?.name ?? null
    }
  } catch (err) {
    scripts.value = []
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
    { title: '固定间隔', value: 'interval' },
    { title: 'Cron 表达式', value: 'cron' },
  ]
  if (props.job?.scheduleKind === 'manual') {
    options.push({ title: '仅手动触发（原有设置）', value: 'manual' })
  }
  return options
})

watch(
  () => props.modelValue,
  (visible) => {
    if (!visible) return
    error.value = null
    selectedScript.value = null
    const job = props.job
    legacyCommand.value = job?.command ?? ''
    legacyCronExpr.value = ''
    const defaults = emptyForm()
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
            workingDir: job.workingDir ?? '',
            agentIds: [...job.agentIds],
            scheduleKind: job.scheduleKind,
            maxConcurrency: String(job.maxConcurrency),
            timeoutSecs: String(job.timeoutSecs),
            enabled: job.enabled,
          }
        : {},
    )
    void loadScripts(job?.command ?? '')
    void loadAgents()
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
    error.value = '请填写任务名称'
    return
  }

  const command = selectedScript.value
    ? scriptCommand(selectedScript.value)
    : isEditing.value
      ? legacyCommand.value.trim()
      : ''
  if (!command) {
    error.value = selectedScript.value ? '脚本路径包含 Windows 命令不支持的字符' : '请选择要执行的脚本'
    return
  }

  const maxConcurrency = Number(form.maxConcurrency)
  if (!Number.isInteger(maxConcurrency) || maxConcurrency < 1) {
    error.value = '最大并发必须是正整数'
    return
  }

  const timeoutSecs = Number(form.timeoutSecs)
  if (!Number.isInteger(timeoutSecs) || timeoutSecs < 1) {
    error.value = '超时时间必须是正整数'
    return
  }

  let scheduleExpr = ''
  if (form.scheduleKind === 'cron') {
    const parts = form.cronParts.map((part) => part.trim())
    if (!legacyCronExpr.value && parts.some((part) => !part || /\s/.test(part))) {
      error.value = '请填写 Cron 的全部六段，每段内不能包含空格'
      return
    }
    scheduleExpr = legacyCronExpr.value || parts.join(' ')
  } else if (form.scheduleKind === 'interval') {
    scheduleExpr = form.intervalExpr.trim()
    if (!scheduleExpr) {
      error.value = '请填写调度间隔'
      return
    }
  }

  const payload = {
    name,
    description: form.description.trim(),
    command,
    workingDir: form.workingDir.trim(),
    agentIds: form.agentIds,
    scheduleKind: form.scheduleKind,
    scheduleExpr,
    enabled: form.enabled,
    maxConcurrency,
    timeoutSecs,
    labels: props.job?.labels ?? {},
  }

  saving.value = true
  try {
    if (props.job) {
      await jobsApi.update(props.job.id, payload)
    } else {
      await jobsApi.create(payload)
    }
    emit('saved')
    open.value = false
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}
</script>
