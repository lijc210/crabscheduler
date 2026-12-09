<template>
  <div class="d-flex align-center ga-2 mb-3">
    <v-btn prepend-icon="mdi-arrow-left" variant="text" size="small" :to="listPath">{{ $t('返回任务列表') }}</v-btn>
  </div>

  <v-alert
    v-if="error"
    type="error"
    variant="tonal"
    class="mb-5"
    closable
    @click:close="error = null"
  >
    {{ error }}
  </v-alert>

  <template v-if="job">
    <div class="page-header">
      <div class="break-anywhere">
        <div class="d-flex align-center ga-3 flex-wrap">
          <h1 class="page-title">{{ job.name }}</h1>
          <v-chip
            :color="job.enabled ? 'success' : autoDisabled ? 'warning' : 'grey'"
            size="small"
            variant="tonal"
            label
            :prepend-icon="autoDisabled ? 'mdi-shield-alert-outline' : undefined"
          >
            {{ job.enabled ? $t('已启用') : autoDisabled ? $t('连续失败停用') : $t('已暂停') }}
          </v-chip>
          <v-chip size="small" variant="tonal" color="secondary" label>
            {{ job.resident ? $t('常驻任务') : scheduleLabel(job.scheduleKind) }}
          </v-chip>
          <v-chip
            v-if="job.groupName"
            size="small"
            variant="tonal"
            color="primary"
            label
            prepend-icon="mdi-folder-outline"
          >
            {{ job.groupName }}
          </v-chip>
        </div>
        <div class="page-subtitle">{{ job.description || $t('暂无描述') }}</div>
      </div>
      <div class="d-flex ga-2 flex-wrap">
        <v-btn
          v-if="canWriteWorkspace"
          variant="tonal"
          prepend-icon="mdi-play"
          :loading="triggering"
          @click="trigger"
        >{{ $t('立即运行') }}</v-btn>
        <v-btn v-if="canWriteWorkspace" variant="tonal" prepend-icon="mdi-pencil" @click="formOpen = true">{{ $t('编辑') }}</v-btn>
        <v-btn
          v-if="canWriteWorkspace"
          variant="tonal"
          prepend-icon="mdi-content-copy"
          :loading="cloning"
          @click="cloneJob"
        >{{ $t('克隆') }}</v-btn>
        <v-btn
          variant="tonal"
          prepend-icon="mdi-refresh"
          :loading="loading"
          @click="loadAll"
        >{{ $t('刷新') }}</v-btn>
        <v-btn
          v-if="canWriteWorkspace"
          color="error"
          variant="text"
          prepend-icon="mdi-delete"
          @click="deleteOpen = true"
        >{{ $t('删除') }}</v-btn>
      </div>
    </div>

    <v-alert v-if="autoDisabled" type="warning" variant="tonal" class="mb-5">
      <div class="d-flex flex-wrap align-center ga-3">
        <span>{{ $t('该任务连续多个执行批次全部失败，已被「连续失败保护」自动停用，定时调度已停止。排查失败原因后重新启用即可恢复。') }}</span>
        <v-btn v-if="canWriteWorkspace" size="small" variant="tonal" color="warning" :loading="enabling"
          prepend-icon="mdi-play" @click="reenable">{{ $t('重新启用') }}</v-btn>
      </div>
    </v-alert>

    <v-row>
      <v-col cols="12" lg="7">
        <v-card class="surface-card h-100">
          <v-card-title class="px-5 pt-5">
            <span class="section-title">{{ $t('执行脚本') }}</span>
          </v-card-title>
          <v-card-text class="px-5">
            <template v-if="job.execution?.runtimeId">
              <div class="mb-1">{{ $t('运行时：') }}<code>{{ job.execution.runtimeId }}</code></div>
              <pre v-if="job.scriptPath" class="code-block mono">{{ job.scriptPath }}</pre>
              <pre v-if="job.execution.args.length" class="code-block mono">{{ formatArgs(job.execution.args) }}</pre>
            </template>
            <template v-else>
              <v-alert type="warning" variant="tonal" density="compact" class="mb-2" role="alert">
                {{ $t('该任务没有执行运行时，无法运行；请编辑任务补选运行时。') }}
              </v-alert>
              <pre class="code-block mono">{{ job.scriptPath || job.command }}</pre>
            </template>
            <div class="text-caption text-medium-emphasis mt-3 break-anywhere">{{ $t('工作目录：') }}<span class="mono">{{ job.workingDir || '（Agent 默认目录）' }}</span>
            </div>
          </v-card-text>
        </v-card>
      </v-col>

      <v-col cols="12" lg="5">
        <v-card class="surface-card h-100">
          <v-card-title class="px-5 pt-5">
            <span class="section-title">{{ $t('调度信息') }}</span>
          </v-card-title>
          <v-card-text class="px-5">
            <div class="info-row">
              <span class="info-label">{{ $t('分组') }}</span>
              <span>{{ job.groupName || '未分组' }}</span>
            </div>
            <div v-if="!job.resident" class="info-row">
              <span class="info-label">{{ $t('调度表达式') }}</span>
              <span class="mono">{{ job.scheduleExpr || '—' }}</span>
            </div>
            <div v-if="!job.resident" class="info-row">
              <span class="info-label">{{ $t('下次运行') }}</span>
              <span>
                {{ formatDateTime(job.nextRunAt) }}
                <span class="text-medium-emphasis">（{{ formatRelative(job.nextRunAt) }}）</span>
              </span>
            </div>
            <div class="info-row">
              <span class="info-label">{{ $t('最大并发批次') }}</span>
              <span>{{ job.maxConcurrency }}</span>
            </div>
            <div v-if="!job.resident" class="info-row">
              <span class="info-label">{{ $t('超时') }}</span>
              <span>{{ job.timeoutSecs }} 秒</span>
            </div>
            <div v-else class="info-row">
              <span class="info-label">{{ $t('重启策略') }}</span>
              <span>{{ residentRestartText }}</span>
            </div>
            <div class="info-row">
              <span class="info-label">{{ $t('执行方式') }}</span>
              <span>{{ job.executionMode === 'all' ? '全部匹配节点执行' : '随机一个节点执行' }}</span>
            </div>
            <div class="info-row">
              <span class="info-label">{{ $t('候选节点') }}</span>
              <span v-if="!job.agentIds.length" class="text-medium-emphasis">{{ Object.keys(job.labels).length ? '按标签匹配' : '不限节点' }}</span>
              <span v-else class="d-flex flex-wrap ga-1">
                <v-chip v-for="id in job.agentIds" :key="id" size="x-small" variant="tonal" label>
                  {{ agentChips.get(id) ?? id }}
                </v-chip>
              </span>
            </div>
            <div class="info-row">
              <span class="info-label">{{ $t('节点标签') }}</span>
              <span class="d-flex flex-wrap ga-1">
                <v-chip
                  v-for="(value, key) in job.labels"
                  :key="key"
                  size="x-small"
                  variant="tonal"
                  color="secondary"
                  label
                >
                  {{ key }}={{ value }}
                </v-chip>
                <span v-if="Object.keys(job.labels).length === 0" class="text-medium-emphasis">{{ $t('无要求') }}</span>
              </span>
            </div>
            <v-divider class="my-3" />
            <div class="info-row">
              <span class="info-label">{{ $t('创建时间') }}</span>
              <span>{{ formatDateTime(job.createdAt) }}</span>
            </div>
            <div class="info-row">
              <span class="info-label">{{ $t('更新时间') }}</span>
              <span>{{ formatDateTime(job.updatedAt) }}</span>
            </div>
          </v-card-text>
        </v-card>
      </v-col>
    </v-row>

    <v-card class="surface-card mt-5">
      <v-card-title class="d-flex align-center px-5 pt-5">
        <span class="section-title">{{ $t('运行历史') }}</span>
        <v-spacer />
        <v-chip size="small" variant="tonal">共 {{ totalRuns }} 次</v-chip>
      </v-card-title>

      <ResponsiveTable :label="$t('任务运行历史')">
        <thead>
          <tr>
            <th class="text-left">{{ $t('状态') }}</th>
            <th class="text-left">{{ $t('触发') }}</th>
            <th class="text-left">{{ $t('开始时间') }}</th>
            <th class="text-left">{{ $t('耗时') }}</th>
            <th class="text-left">{{ $t('退出码') }}</th>
            <th class="text-left">{{ $t('节点') }}</th>
          </tr>
        </thead>
        <tbody role="rowgroup">
          <tr
            v-for="run in runs"
            :key="run.id"
            class="hover-row"
            role="row"
            tabindex="0"
            @click="openRun(run)"
            @keydown.enter.self="openRun(run)"
          >
            <td role="cell" :data-label="$t('状态')"><StatusChip :status="run.status" /></td>
            <td role="cell" :data-label="$t('触发')" class="text-medium-emphasis">{{ triggerLabel(run.trigger) }}</td>
            <td role="cell" :data-label="$t('开始时间')" class="text-medium-emphasis">{{ formatDateTime(run.startedAt) }}</td>
            <td role="cell" :data-label="$t('耗时')" class="text-medium-emphasis">{{ formatDuration(run.durationMs) }}</td>
            <td role="cell" :data-label="$t('退出码')" class="mono text-medium-emphasis">{{ run.exitCode ?? '—' }}</td>
            <td role="cell" :data-label="$t('节点')" class="text-medium-emphasis"
              :title="run.agentId ?? run.targetAgentId ?? undefined">
              <div>
                {{ runAgentLabel(run) }}
                <v-btn class="mobile-run-action" size="small" variant="text" prepend-icon="mdi-text-box-outline"
                  @click.stop="openRun(run)">{{ $t('查看输出') }}</v-btn>
              </div>
            </td>
          </tr>
          <tr v-if="!loading && runs.length === 0" role="row">
            <td colspan="6" role="cell">
              <div class="empty-hint">{{ $t('该任务还没有运行记录。') }}</div>
            </td>
          </tr>
        </tbody>
      </ResponsiveTable>

      <v-card-actions v-if="totalRuns > runLimit" class="px-5 pb-4">
        <span class="text-caption text-medium-emphasis">
          第 {{ runPage }} / {{ runPages }} 页
        </span>
        <v-spacer />
        <v-btn
          icon="mdi-chevron-left"
          :aria-label="$t('上一页')"
          variant="text"
          size="small"
          :disabled="runOffset === 0"
          @click="changePage(-1)"
        />
        <v-btn
          icon="mdi-chevron-right"
          :aria-label="$t('下一页')"
          variant="text"
          size="small"
          :disabled="runOffset + runLimit >= totalRuns"
          @click="changePage(1)"
        />
      </v-card-actions>
    </v-card>
  </template>

  <v-skeleton-loader v-else-if="loading" type="card, table" class="mt-6" />

  <JobFormDialog v-model="formOpen" :job="job" @saved="handleSaved" />
  <RunDetailDialog v-model="runDialogOpen" :run="selectedRun" />

  <v-dialog v-model="deleteOpen" max-width="480">
    <v-card>
      <v-card-title class="pt-5 px-6">{{ $t('删除任务') }}</v-card-title>
      <v-card-text class="px-6">{{ $t('确认删除') }}<strong>{{ job?.name }}</strong>{{ $t('？删除后不再调度，任务会从列表和统计中消失，但执行记录会保留，仍可查看。') }}<v-checkbox
          v-model="purgeOnDelete"
          class="mt-4"
          density="compact"
          hide-details
          :disabled="deleting"
          color="error"
          :label="$t('同时删除全部执行记录与日志（不可恢复）')"
        />
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="deleting" @click="deleteOpen = false">{{ $t('取消') }}</v-btn>
        <v-btn color="error" :loading="deleting" @click="confirmDelete">
          {{ purgeOnDelete ? '彻底删除' : '删除' }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-snackbar
    v-model="snackbar.open"
    :color="snackbar.color"
    timeout="2500"
    location="bottom right"
  >
    {{ snackbar.message }}
  </v-snackbar>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { agentsApi, jobsApi } from '@/api'
import { canWriteWorkspace } from '@/api/auth'
import JobFormDialog from '@/components/JobFormDialog.vue'
import { formatArgs } from '@/utils/executionOptions'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import RunDetailDialog from '@/components/RunDetailDialog.vue'
import StatusChip from '@/components/StatusChip.vue'
import type { AgentOverview, JobRun, JobView } from '@/types'
import { useI18n } from 'vue-i18n'
const { t } = useI18n()
import {
  formatDateTime,
  formatDuration,
  formatRelative,
  scheduleLabel,
  triggerLabel,
} from '@/utils/format'

const route = useRoute()
const router = useRouter()

const jobId = computed(() => String(route.params.id ?? ''))

const job = ref<JobView | null>(null)

const residentRestartText = computed(() => {
  const policy = job.value?.retryPolicy
  if (!policy) return t('失败后停止，需手动启用或立即运行')
  const attempts = policy.maxAttempts > 0 ? `最多 ${policy.maxAttempts} 次` : t('不限次数')
  const backoff = policy.backoff === 'exponential' ? t('，指数退避') : ''
  return `失败后自动重试（${attempts}，间隔 ${policy.delaySecs} 秒${backoff}）；正常退出后停止`
})
/// 常驻任务有独立列表页，返回与删除后的跳转都跟随任务类型。
const listPath = computed(() => (job.value?.resident ? '/daemons' : '/jobs'))
const agents = ref<AgentOverview[]>([])
const agentChips = computed(
  () => new Map(agents.value.map((agent) => [agent.id, `${agent.name} · ${agent.hostname}`])),
)
const agentNames = computed(() => new Map(agents.value.map((agent) => [agent.id, agent.name])))
/** Node name for the assigned (or still targeted) node, else a short id. */
function runAgentLabel(run: JobRun) {
  const id = run.agentId ?? run.targetAgentId
  if (!id) return '—'
  return agentNames.value.get(id) ?? id.slice(0, 8)
}
const runs = ref<JobRun[]>([])
const totalRuns = ref(0)
const loading = ref(false)
const triggering = ref(false)
const cloning = ref(false)
const enabling = ref(false)
const error = ref<string | null>(null)

const runLimit = 20
const runOffset = ref(0)
const runPage = computed(() => Math.floor(runOffset.value / runLimit) + 1)
const runPages = computed(() => Math.max(1, Math.ceil(totalRuns.value / runLimit)))

const formOpen = ref(false)
const deleteOpen = ref(false)
const deleting = ref(false)
/// Opt-in: deleting a job keeps its history unless this is checked.
const purgeOnDelete = ref(false)

const selectedRun = ref<JobRun | null>(null)
const runDialogOpen = ref(false)

const snackbar = reactive({
  open: false,
  message: '',
  color: 'success',
})

/// The guard turned this task off, as opposed to a manual pause.
const autoDisabled = computed(
  () => !job.value?.enabled && job.value?.disableReason === 'consecutive_failures',
)

async function reenable() {
  if (!job.value) return
  enabling.value = true
  try {
    await jobsApi.update(job.value.id, { enabled: true })
    await loadAll()
    notify(t('任务已重新启用，定时调度恢复'))
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    enabling.value = false
  }
}

function notify(message: string, color = 'success') {
  snackbar.message = message
  snackbar.color = color
  snackbar.open = true
}

async function loadJob() {
  job.value = await jobsApi.get(jobId.value)
}

async function loadRuns() {
  const page = await jobsApi.runs(jobId.value, runLimit, runOffset.value)
  runs.value = page.items
  totalRuns.value = page.total
}

async function loadAll() {
  loading.value = true
  error.value = null
  try {
    await Promise.all([loadJob(), loadRuns()])
    void agentsApi.list().then(
      (list) => { agents.value = list },
      () => { agents.value = [] },
    )
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

function changePage(delta: number) {
  const next = runOffset.value + delta * runLimit
  if (next < 0) return
  runOffset.value = next
  void loadRuns().catch((err: unknown) => {
    notify(err instanceof Error ? err.message : String(err), 'error')
  })
}

function openRun(run: JobRun) {
  selectedRun.value = run
  runDialogOpen.value = true
}

async function trigger() {
  triggering.value = true
  try {
    const { runIds } = await jobsApi.trigger(jobId.value)
    notify(`${runIds?.length ?? 1} 条执行已入队`)
    window.setTimeout(() => {
      void loadAll()
    }, 700)
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    triggering.value = false
  }
}

async function handleSaved() {
  await loadAll()
  notify(t('任务已保存'))
}

async function cloneJob() {
  cloning.value = true
  try {
    const created = await jobsApi.clone(jobId.value)
    notify(`已克隆为「${created.name}」，新任务默认停用`)
    await router.push(`/jobs/${created.id}`)
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    cloning.value = false
  }
}

async function confirmDelete() {
  deleting.value = true
  try {
    await jobsApi.remove(jobId.value, purgeOnDelete.value)
    await router.push(listPath.value)
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
    deleting.value = false
    deleteOpen.value = false
  }
}

onMounted(() => {
  void loadAll()
})
</script>

<style scoped>
.info-row {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: 7px 0;
  font-size: 0.85rem;
}

.info-label {
  color: var(--app-faint);
  flex-shrink: 0;
}

.info-row > :last-child {
  min-width: 0;
  overflow-wrap: anywhere;
  text-align: end;
}
</style>
