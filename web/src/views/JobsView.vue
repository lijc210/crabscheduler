<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">{{ isResidentView ? $t('常驻任务') : $t('定时任务') }}</h1>
      <div class="page-subtitle">
        {{ isResidentView
          ? $t('常驻任务由节点持续运行，异常退出自动退避重启；停用任务会停止进程')
          : $t('定义调度规则与执行命令，任务由在线节点认领执行') }}
      </div>
    </div>
    <div class="d-flex flex-wrap align-center ga-2">
      <v-btn v-if="canWriteWorkspace" variant="tonal" prepend-icon="mdi-folder-cog-outline"
        @click="groupManagerOpen = true">{{ $t('分组管理') }}</v-btn>
      <v-btn v-if="canWriteWorkspace" color="primary" prepend-icon="mdi-plus" @click="openCreate(isResidentView)">
        {{ isResidentView ? $t('新建常驻任务') : $t('新建任务') }}
      </v-btn>
    </div>
  </div>

  <JobNavTabs />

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

  <v-card class="surface-card">
    <v-card-text class="d-flex flex-wrap align-center ga-3">
      <v-text-field v-model="search" :label="$t('搜索任务')" :placeholder="$t('名称、描述或命令')"
        prepend-inner-icon="mdi-magnify" clearable density="compact" variant="outlined" hide-details class="job-search-filter" />
      <v-autocomplete v-model="filterAgent" :items="agentOptions" :label="$t('节点任务')" clearable
        :placeholder="$t('输入名称或主机名搜索')" :no-data-text="$t('没有匹配的节点')"
        density="compact" variant="outlined" hide-details class="job-list-filter" />
      <v-select v-model="filterLabel" :items="labelOptions" :label="$t('标签任务')" :placeholder="$t('全部标签')" clearable
        density="compact" variant="outlined" hide-details class="job-list-filter" />
      <v-select v-if="groups.length" v-model="filterGroup" :items="groupFilterOptions" :label="$t('分组')" :placeholder="$t('全部分组')" clearable
        density="compact" variant="outlined" hide-details class="job-list-filter" />
      <v-switch v-if="groups.length" v-model="groupByGroup" color="primary" :label="$t('按分组显示')" density="compact" hide-details
        class="job-group-switch" />
      <v-btn v-if="showGroupHeaders" variant="text" size="small"
        :prepend-icon="allCollapsed ? 'mdi-unfold-more-horizontal' : 'mdi-unfold-less-horizontal'"
        @click="toggleAllGroups">
        {{ allCollapsed ? $t('全部展开') : $t('全部收起') }}
      </v-btn>
      <span v-if="!loading && !error" class="text-caption text-medium-emphasis">{{ $t('显示') }} {{ filteredJobs.length }} / {{ tabJobs.length }} 个任务</span>
      <v-btn v-if="filtersActive" variant="text" size="small" @click="resetFilters">{{ $t('清除筛选') }}</v-btn>
    </v-card-text>
    <ResponsiveTable :label="$t('任务列表')">
      <thead>
        <tr>
          <th class="text-left">{{ $t('任务') }}</th>
          <th class="text-left">{{ $t('描述') }}</th>
          <th class="text-left">{{ $t('调度') }}</th>
          <th class="text-left">{{ $t('启用') }}</th>
          <th class="text-left">{{ $t('下次运行') }}</th>
          <th class="text-left">{{ $t('并发 / 超时') }}</th>
          <th class="text-right">{{ $t('操作') }}</th>
        </tr>
      </thead>
      <tbody v-for="section in displaySections" :key="section.key" role="rowgroup">
        <tr v-if="showGroupHeaders" class="job-group-row" role="row">
          <td colspan="7" role="cell">
            <button
              type="button"
              class="job-group-toggle"
              :aria-expanded="!collapsedGroups.has(section.key)"
              @click="toggleGroup(section.key)"
            >
              <v-icon icon="mdi-folder-outline" size="small" />
              <span class="font-weight-medium">{{ section.name }}</span>
              <v-chip size="x-small" variant="tonal">{{ section.count }}</v-chip>
              <v-icon
                :icon="collapsedGroups.has(section.key) ? 'mdi-chevron-right' : 'mdi-chevron-down'" size="small" />
            </button>
          </td>
        </tr>
        <tr v-for="job in section.jobs" :key="job.id" role="row"
          :class="['job-row', { 'job-row--nested': showGroupHeaders }]">
          <td role="cell" class="job-name-cell">
            <div class="job-name-line">
              <v-icon v-if="showGroupHeaders" icon="mdi-file-code-outline" size="18" class="job-tree"
                aria-hidden="true" />
              <router-link
                :to="`/jobs/${job.id}`"
                class="text-decoration-none font-weight-medium"
                :title="job.scriptPath || scriptLabel(job.command)"
              >
                {{ job.name }}
              </router-link>
            </div>
          </td>
          <td role="cell" :data-label="$t('描述')" class="job-desc-cell">
            <span v-if="job.description" :title="job.description">{{ job.description }}</span>
            <span v-else class="text-medium-emphasis">—</span>
          </td>
          <td role="cell" :data-label="$t('调度')">
            <div class="job-inline-meta">
              <v-chip size="small" variant="tonal" color="secondary" label>
                {{ job.resident ? $t('常驻任务') : scheduleLabel(job.scheduleKind) }}
              </v-chip>
              <span class="text-caption text-medium-emphasis mono">
                {{ job.resident ? $t('异常退出自动重启') : job.scheduleExpr || '—' }}
              </span>
            </div>
          </td>
          <td role="cell" :data-label="$t('启用')">
            <v-switch
              :model-value="job.enabled"
              color="primary"
              density="compact"
              hide-details
              :aria-label="$t('启用任务') + ' ' + job.name"
              :disabled="!canWriteWorkspace || pendingId === job.id"
              @update:model-value="(value) => toggleEnabled(job, value === true)"
            />
          </td>
          <td role="cell" :data-label="$t('下次运行')" class="text-medium-emphasis">
            <div v-if="job.enabled" class="job-inline-meta">
              <span>{{ formatDateTime(job.nextRunAt) }}</span>
              <span class="text-caption">· {{ formatRelative(job.nextRunAt) }}</span>
            </div>
            <v-tooltip v-else-if="job.disableReason === 'consecutive_failures'" location="top" max-width="280"
              :text="$t('连续失败达到上限后由系统自动停用，避免定时任务空转；排查原因后重新启用即可恢复调度')">
              <template #activator="{ props: tipProps }">
                <v-chip v-bind="tipProps" size="small" color="warning" variant="tonal" label
                  prepend-icon="mdi-shield-alert-outline">{{ $t('连续失败停用') }}</v-chip>
              </template>
            </v-tooltip>
            <span v-else>{{ $t('已暂停') }}</span>
          </td>
          <td role="cell" :data-label="$t('并发 / 超时')" class="text-medium-emphasis job-num-cell">
            {{ job.maxConcurrency }} / {{ job.resident ? '不限时' : `${job.timeoutSecs}s` }}
          </td>
          <td role="cell" class="text-right job-actions-cell">
            <v-menu location="bottom end">
              <template #activator="{ props: menuProps }">
                <v-btn
                  v-bind="menuProps"
                  icon="mdi-dots-vertical"
                  variant="text"
                  size="small"
                  :aria-label="`${job.name} 的操作`"
                />
              </template>
              <v-list density="compact">
                <v-list-item
                  prepend-icon="mdi-calendar-clock-outline"
                  :title="$t('查看任务计划')"
                  @click="previewTarget = job"
                />
                <v-list-item
                  v-if="canWriteWorkspace"
                  prepend-icon="mdi-play-circle-outline"
                  :title="$t('立即运行')"
                  :disabled="pendingId === job.id"
                  @click="trigger(job)"
                />
                <v-list-item
                  v-if="canWriteWorkspace"
                  prepend-icon="mdi-pencil-outline"
                  :title="$t('编辑')"
                  @click="openEdit(job)"
                />
                <v-list-item
                  v-if="canWriteWorkspace"
                  prepend-icon="mdi-content-copy"
                  :title="$t('克隆')"
                  :disabled="pendingId === job.id"
                  @click="cloneJob(job)"
                />
                <v-list-item
                  v-if="canWriteWorkspace"
                  prepend-icon="mdi-folder-move-outline"
                  :title="$t('移动到分组')"
                  @click="openMoveGroup(job)"
                />
                <v-list-item
                  v-if="canWriteWorkspace"
                  prepend-icon="mdi-delete-outline"
                  :title="$t('删除')"
                  base-color="error"
                  @click="deleteTarget = job"
                />
              </v-list>
            </v-menu>
          </td>
        </tr>
      </tbody>
      <tbody v-if="!loading && filteredJobs.length === 0" role="rowgroup">
        <tr role="row">
          <td colspan="7" role="cell">
            <div class="empty-hint">
              <v-icon :icon="isResidentView ? 'mdi-restart' : 'mdi-calendar-plus'" size="40" class="mb-3" />
              <div class="text-subtitle-1 mb-1">
                {{ filtersActive
                  ? '没有匹配当前筛选的任务'
                  : isResidentView ? '还没有常驻任务' : '还没有任务' }}
              </div>
              <div v-if="canWriteWorkspace && !filtersActive" class="mb-4">
                {{ isResidentView
                  ? '常驻任务由 Agent 持续运行，异常退出自动退避重启；禁用任务会停止进程。'
                  : '创建第一个任务，让调度器替你跑起来。' }}
              </div>
              <v-btn v-if="canWriteWorkspace && !filtersActive" color="primary" prepend-icon="mdi-plus"
                @click="openCreate(isResidentView)">
                {{ isResidentView ? '新建常驻任务' : '新建任务' }}
              </v-btn>
            </div>
          </td>
        </tr>
      </tbody>
    </ResponsiveTable>
  </v-card>

  <JobFormDialog v-model="formOpen" :job="editingJob" :preset-resident="presetResident" @saved="handleSaved" />
  <JobGroupManagerDialog v-model="groupManagerOpen" @changed="load" />

  <v-dialog v-model="previewOpen" max-width="520" aria-labelledby="schedule-preview-title">
    <v-card>
      <v-card-title id="schedule-preview-title" class="pt-5 px-6">{{ $t('执行时间预览') }}</v-card-title>
      <v-card-text class="px-6">
        <div class="font-weight-medium">{{ previewTarget?.name }}</div>
        <div v-if="previewTarget" class="text-caption text-medium-emphasis mb-4">
          {{ scheduleText(previewTarget) }}
        </div>
        <v-progress-linear v-if="previewLoading" indeterminate :aria-label="$t('正在加载执行时间')" />
        <v-alert v-else-if="previewError" variant="tonal" type="error" density="compact">
          {{ previewError }}
        </v-alert>
        <template v-else-if="preview">
          <p v-if="!preview.enabled">{{ $t('任务已暂停，不会自动触发。') }}</p>
          <p v-else-if="previewTarget?.scheduleKind === 'manual'">{{ $t('此任务仅手动触发，没有计划时间。') }}</p>
          <p v-else-if="!preview.runTimes.length">{{ $t('没有未来的计划触发时间。') }}</p>
          <template v-else>
            <p class="text-caption text-medium-emphasis mb-2">{{ $t('以下为预计触发时间（浏览器本地时间），实际执行受节点与并发限制影响。') }}</p>
            <ol class="pl-6">
              <li v-for="time in preview.runTimes" :key="time" class="py-1">
                <time :datetime="time" class="mono">{{ formatDateTime(time) }}</time>
              </li>
            </ol>
          </template>
        </template>
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" @click="previewOpen = false">{{ $t('关闭') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="deleteOpen" max-width="480">
    <v-card>
      <v-card-title class="pt-5 px-6">{{ $t('删除任务') }}</v-card-title>
      <v-card-text class="px-6">{{ $t('确认删除') }}<strong>{{ deleteTarget?.name }}</strong>{{ $t('？删除后不再调度，任务会从列表和统计中消失，但执行记录会保留，仍可查看。') }}<v-checkbox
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
        <v-btn variant="text" :disabled="deleting" @click="deleteTarget = null">{{ $t('取消') }}</v-btn>
        <v-btn color="error" :loading="deleting" @click="confirmDelete">
          {{ purgeOnDelete ? '彻底删除' : '删除' }}
        </v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="moveGroupOpen" max-width="440">
    <v-card>
      <v-card-title class="pt-5 px-6">{{ $t('移动到分组') }}</v-card-title>
      <v-card-text class="px-6">{{ $t('选择') }}<strong>{{ moveGroupTarget?.name }}</strong>{{ $t('的目标分组：') }}<v-select
          v-model="moveGroupId"
          class="mt-3"
          :items="moveGroupOptions"
          :label="$t('目标分组')"
          hide-details="auto"
        />
        <div class="text-caption text-medium-emphasis mt-3">{{ $t('选择「未分组」可将任务移出当前分组；需要新建分组请到任务编辑或分组管理中操作。') }}</div>
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="movingGroup" @click="moveGroupOpen = false">{{ $t('取消') }}</v-btn>
        <v-btn color="primary" :loading="movingGroup" @click="confirmMoveGroup">{{ $t('移动') }}</v-btn>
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
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { agentsApi, jobGroupsApi, jobsApi } from '@/api'
import { canWriteWorkspace } from '@/api/auth'
import JobFormDialog from '@/components/JobFormDialog.vue'
import JobGroupManagerDialog from '@/components/JobGroupManagerDialog.vue'
import JobNavTabs from '@/components/JobNavTabs.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import type { AgentOverview, JobGroupView, JobSchedulePreview, JobView } from '@/types'
import { formatDateTime, formatRelative, scheduleLabel, scheduleText, scriptLabel } from '@/utils/format'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const route = useRoute()
const router = useRouter()

const jobs = ref<JobView[]>([])
/// 常驻任务现在是独立页面（`/daemons`），列表逻辑与普通任务共用。
const isResidentView = computed(() => route.name === 'daemons')
const loading = ref(false)
const error = ref<string | null>(null)
const pendingId = ref<string | null>(null)
const filterAgent = ref<string | null>(null)
const search = ref('')
const filterLabel = ref<string | null>(null)
const groups = ref<JobGroupView[]>([])
const filterGroup = ref<string | null>(null)
const groupByGroup = ref(true)
const collapsedGroups = ref(new Set<string>())
const groupManagerOpen = ref(false)
const groupFilterOptions = computed(() => [
  { title: t('未分组'), value: 'none' },
  ...groups.value.map((group) => ({ title: group.name, value: group.id })),
])
const agents = ref<AgentOverview[]>([])
const agentOptions = computed(() => [
  { title: t('全部节点'), value: '' },
  ...agents.value.map((agent) => ({ title: `${agent.name} · ${agent.hostname}`, value: agent.id })),
])
const labelOptions = computed(() => {
  const labels = new Map<string, { title: string; value: string }>()
  for (const job of jobs.value) {
    for (const [key, value] of Object.entries(job.labels)) {
      const encoded = JSON.stringify([key, value])
      labels.set(encoded, { title: `${key}=${value}`, value: encoded })
    }
  }
  return [
    { title: t('无标签'), value: 'none' },
    ...Array.from(labels.values()).sort((left, right) => left.title.localeCompare(right.title, 'zh-CN')),
  ]
})
const filtersActive = computed(() => Boolean(filterAgent.value || search.value?.trim() || filterLabel.value || filterGroup.value))
/// 定时任务与常驻任务共享同一份列表，只按归类切分展示。
const scheduledJobs = computed(() => jobs.value.filter((job) => !job.resident))
const residentJobs = computed(() => jobs.value.filter((job) => job.resident))
const tabJobs = computed(() => (isResidentView.value ? residentJobs.value : scheduledJobs.value))
const filteredJobs = computed(() => {
  const query = search.value?.trim().toLocaleLowerCase() ?? ''
  return tabJobs.value.filter((job) => {
    if (filterGroup.value === 'none' && job.groupId) return false
    if (filterGroup.value && filterGroup.value !== 'none' && job.groupId !== filterGroup.value) return false
    if (filterLabel.value === 'none' && Object.keys(job.labels).length > 0) return false
    if (filterLabel.value && filterLabel.value !== 'none') {
      const [key, value] = JSON.parse(filterLabel.value) as [string, string]
      if (job.labels[key] !== value) return false
    }
    if (!query) return true
    return [job.name, job.description, job.scriptPath, job.command, job.groupName, job.id]
      .some((value) => value?.toLocaleLowerCase().includes(query))
  })
})

interface JobSection {
  key: string
  name: string
  count: number
  jobs: JobView[]
}

/// Groups keep their server-defined order; ungrouped jobs always come last.
const groupSections = computed<JobSection[]>(() => {
  const sections = groups.value.map<JobSection>((group) => ({
    key: group.id,
    name: group.name,
    count: 0,
    jobs: [],
  }))
  const byId = new Map(sections.map((section) => [section.key, section]))
  const ungrouped: JobSection = { key: 'none', name: t('未分组'), count: 0, jobs: [] }
  for (const job of filteredJobs.value) {
    const target = (job.groupId && byId.get(job.groupId)) || ungrouped
    target.jobs.push(job)
  }
  for (const section of sections) section.count = section.jobs.length
  ungrouped.count = ungrouped.jobs.length
  const visible = sections.filter((section) => section.count > 0)
  if (ungrouped.count > 0) visible.push(ungrouped)
  return visible
})

const displaySections = computed<JobSection[]>(() => {
  if (!groupByGroup.value) {
    return [{
      key: 'all',
      name: '',
      count: filteredJobs.value.length,
      jobs: filteredJobs.value,
    }]
  }
  return groupSections.value.map((section) => (
    collapsedGroups.value.has(section.key) ? { ...section, jobs: [] } : section
  ))
})

/// Without any named group the single Ungrouped heading is only noise.
const showGroupHeaders = computed(() => (
  groupByGroup.value
  && (groupSections.value.length > 1 || groupSections.value[0]?.key !== 'none')
))

function toggleGroup(key: string) {
  const next = new Set(collapsedGroups.value)
  if (next.has(key)) next.delete(key)
  else next.add(key)
  collapsedGroups.value = next
}

/// 仅当前可见的分组参与判断，避免被筛选隐藏的分组影响按钮文案。
const allCollapsed = computed(() => (
  showGroupHeaders.value
  && groupSections.value.length > 0
  && groupSections.value.every((section) => collapsedGroups.value.has(section.key))
))

/// 有任一分组展开时全部收起；已全部收起时改为全部展开。
function toggleAllGroups() {
  collapsedGroups.value = allCollapsed.value
    ? new Set()
    : new Set(groupSections.value.map((section) => section.key))
}

// Deleting a group must not leave the list filtered on a missing id.
watch(groups, (list) => {
  if (
    filterGroup.value
    && filterGroup.value !== 'none'
    && !list.some((group) => group.id === filterGroup.value)
  ) {
    filterGroup.value = null
  }
})
let listRequest = 0

const formOpen = ref(false)
const editingJob = ref<JobView | null>(null)
const presetResident = ref(false)

const previewTarget = ref<JobView | null>(null)
const preview = ref<JobSchedulePreview | null>(null)
const previewLoading = ref(false)
const previewError = ref<string | null>(null)
const previewOpen = computed({
  get: () => previewTarget.value !== null,
  set: (value: boolean) => {
    if (!value) previewTarget.value = null
  },
})

watch(previewTarget, async (job, _previous, onCleanup) => {
  if (!job) return
  let active = true
  onCleanup(() => { active = false })
  preview.value = null
  previewError.value = null
  previewLoading.value = true
  try {
    const result = await jobsApi.schedulePreview(job.id)
    if (active) preview.value = result
  } catch (err) {
    if (active) previewError.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (active) previewLoading.value = false
  }
})

const deleteTarget = ref<JobView | null>(null)
const deleting = ref(false)
/// Opt-in: deleting a job keeps its history unless this is checked.
const purgeOnDelete = ref(false)

/// 「移动到分组」快捷操作；`none` 表示未分组。
const moveGroupTarget = ref<JobView | null>(null)
const moveGroupId = ref<string>('none')
const movingGroup = ref(false)
const moveGroupOpen = ref(false)
const moveGroupOptions = computed(() => [
  { title: t('未分组'), value: 'none' },
  ...groups.value.map((group) => ({ title: group.name, value: group.id })),
])

function openMoveGroup(job: JobView) {
  moveGroupTarget.value = job
  moveGroupId.value = job.groupId ?? 'none'
  moveGroupOpen.value = true
}

async function confirmMoveGroup() {
  const target = moveGroupTarget.value
  if (!target) return
  movingGroup.value = true
  try {
    const updated = await jobsApi.update(target.id, {
      groupId: moveGroupId.value === 'none' ? null : moveGroupId.value,
    })
    moveGroupOpen.value = false
    // 分组头部的任务计数来自分组接口，移动后整表刷新一次。
    await load()
    notify(
      updated.groupName
        ? `「${target.name}」已移动到「${updated.groupName}」分组`
        : `「${target.name}」已移出分组`,
    )
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    movingGroup.value = false
  }
}

const snackbar = reactive({
  open: false,
  message: '',
  color: 'success',
})

const deleteOpen = computed({
  get: () => deleteTarget.value !== null,
  set: (value: boolean) => {
    if (!value) {
      deleteTarget.value = null
      purgeOnDelete.value = false
    }
  },
})

async function load() {
  const request = ++listRequest
  loading.value = true
  error.value = null
  try {
    const [result, groupList] = await Promise.all([
      jobsApi.list(filterAgent.value || undefined),
      // Grouping is decorative; a failed group fetch must not hide the job list.
      jobGroupsApi.list().catch(() => [] as JobGroupView[]),
    ])
    if (request === listRequest) {
      jobs.value = result
      groups.value = groupList
    }
  } catch (err) {
    if (request === listRequest) error.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (request === listRequest) loading.value = false
  }
}

function notify(message: string, color = 'success') {
  snackbar.message = message
  snackbar.color = color
  snackbar.open = true
}

function resetFilters() {
  search.value = ''
  filterLabel.value = null
  filterAgent.value = null
  filterGroup.value = null
}

function openCreate(resident = false) {
  editingJob.value = null
  presetResident.value = resident
  formOpen.value = true
}

function openEdit(job: JobView) {
  editingJob.value = job
  presetResident.value = false
  formOpen.value = true
}

async function handleSaved(job: JobView) {
  deleteTarget.value = null
  // 常驻与定时任务分属不同页面；任务类型变化后跟随跳转，避免保存完就从当前列表消失。
  const switched = job.resident !== isResidentView.value
  if (switched) await router.replace(job.resident ? '/daemons' : '/jobs')
  await load()
  notify(switched ? `任务已保存，已切换到${job.resident ? t('常驻任务') : t('定时任务')}` : t('任务已保存'))
}

async function trigger(job: JobView) {
  pendingId.value = job.id
  try {
    const { runIds } = await jobsApi.trigger(job.id)
    notify(`已触发「${job.name}」，${runIds?.length ?? 1} 条执行已入队`)
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    pendingId.value = null
  }
}

async function cloneJob(job: JobView) {
  pendingId.value = job.id
  try {
    const created = await jobsApi.clone(job.id)
    await load()
    notify(`已克隆为「${created.name}」，新任务默认停用，可在编辑后启用`)
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    pendingId.value = null
  }
}

async function toggleEnabled(job: JobView, enabled: boolean) {
  try {
    const updated = await jobsApi.update(job.id, { enabled })
    const index = jobs.value.findIndex((item) => item.id === job.id)
    if (index >= 0) jobs.value[index] = updated
    notify(enabled ? t('任务已启用') : t('任务已暂停'))
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  }
}

async function confirmDelete() {
  if (!deleteTarget.value) return
  deleting.value = true
  const purge = purgeOnDelete.value
  try {
    await jobsApi.remove(deleteTarget.value.id, purge)
    deleteTarget.value = null
    purgeOnDelete.value = false
    await load()
    notify(purge ? t('任务及执行记录已删除') : t('任务已删除，执行记录已保留'))
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    deleting.value = false
  }
}

watch(filterAgent, () => {
  jobs.value = []
  void load()
})
onMounted(async () => {
  await load()
  try {
    agents.value = await agentsApi.list()
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  }
})
</script>

<style scoped>
.job-list-filter {
  flex: 1 1 220px;
  max-width: 320px;
}

.job-search-filter {
  flex: 1 1 260px;
  max-width: 380px;
}

.job-name-cell {
  max-width: 420px;
}

/* 调度、下次运行等列的信息排成一行，避免单元格内换行。 */
.job-inline-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  white-space: nowrap;
}

/* 操作列固定不换行，否则按钮会被挤成竖排把行高撑大。 */
.job-actions-cell,
.job-num-cell {
  white-space: nowrap;
}

thead th {
  white-space: nowrap;
}

/* 分组下的任务缩进一级，用树形连接符表示挂在组标题之下。 */
.job-row--nested > .job-name-cell {
  padding-left: 46px;
}

.job-name-line {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.job-name-line > a {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 描述独立成列：桌面端单行省略，移动端交给全局响应式规则换行。 */
@media (min-width: 960px) {
  .job-desc-cell {
    max-width: 280px;
  }

  .job-desc-cell > span {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
}

.job-tree {
  flex: 0 0 auto;
  margin-left: -26px;
  color: var(--app-muted);
}

.job-group-switch {
  flex: 0 0 auto;
}

.job-group-row > td {
  background: rgba(var(--v-theme-primary), 0.05);
  padding-top: 14px;
  padding-bottom: 6px;
}

.job-group-toggle {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 2px 4px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: inherit;
  font: inherit;
  cursor: pointer;
}

.job-group-toggle:focus-visible {
  outline: 2px solid rgb(var(--v-theme-primary));
  outline-offset: 2px;
}

@media (max-width: 959.98px) {
  .job-name-cell .text-truncate {
    overflow-wrap: anywhere;
    white-space: normal;
  }

  .job-row--nested > .job-name-cell {
    padding-left: 0;
  }

  /* 移动端卡片布局里把操作菜单挪到卡片右上角，避免单独占一行。 */
  .job-row {
    position: relative;
  }

  .job-row > .job-name-cell {
    padding-right: 44px;
  }

  .job-actions-cell {
    position: absolute !important;
    top: 4px;
    right: 0;
  }

  .job-tree {
    display: none;
  }

  .job-name-line > a {
    overflow-wrap: anywhere;
    white-space: normal;
  }

  .job-name-line {
    flex-wrap: wrap;
  }

  .job-desc-cell {
    max-width: none;
    overflow-wrap: anywhere;
    white-space: normal;
  }

  .job-inline-meta {
    flex-wrap: wrap;
    white-space: normal;
  }
}
</style>
