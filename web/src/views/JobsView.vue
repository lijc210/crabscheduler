<template>
  <div class="page-header">
    <div>
      <div class="page-title">任务管理</div>
      <div class="page-subtitle">定义调度规则与执行命令，任务由在线节点认领执行</div>
    </div>
    <div class="d-flex ga-2">
      <v-btn variant="tonal" prepend-icon="mdi-refresh" :loading="loading" @click="load">
        刷新
      </v-btn>
      <v-btn color="primary" prepend-icon="mdi-plus" @click="openCreate">
        新建任务
      </v-btn>
    </div>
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

  <v-card class="surface-card">
    <v-table density="comfortable" hover>
      <thead>
        <tr>
          <th class="text-left">任务</th>
          <th class="text-left">调度</th>
          <th class="text-left">启用</th>
          <th class="text-left">下次运行</th>
          <th class="text-left">并发 / 超时</th>
          <th class="text-right">操作</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="job in jobs" :key="job.id">
          <td style="max-width: 420px">
            <router-link
              :to="`/jobs/${job.id}`"
              class="text-decoration-none font-weight-medium"
            >
              {{ job.name }}
            </router-link>
            <div class="text-caption text-medium-emphasis mono text-truncate">
              {{ job.command }}
            </div>
            <div v-if="job.description" class="text-caption text-medium-emphasis">
              {{ job.description }}
            </div>
          </td>
          <td>
            <v-chip size="small" variant="tonal" color="secondary" label>
              {{ scheduleLabel(job.scheduleKind) }}
            </v-chip>
            <div class="text-caption text-medium-emphasis mt-1 mono">
              {{ job.scheduleExpr || '—' }}
            </div>
          </td>
          <td>
            <v-switch
              :model-value="job.enabled"
              color="primary"
              density="compact"
              hide-details
              :disabled="pendingId === job.id"
              @update:model-value="(value) => toggleEnabled(job, value === true)"
            />
          </td>
          <td class="text-medium-emphasis">
            <template v-if="job.enabled">
              <div>{{ formatDateTime(job.nextRunAt) }}</div>
              <div class="text-caption">{{ formatRelative(job.nextRunAt) }}</div>
            </template>
            <template v-else>已暂停</template>
          </td>
          <td class="text-medium-emphasis">
            {{ job.maxConcurrency }} / {{ job.timeoutSecs }}s
          </td>
          <td class="text-right">
            <v-tooltip text="立即运行" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-play-circle-outline"
                  variant="text"
                  size="small"
                  color="primary"
                  :loading="pendingId === job.id"
                  @click="trigger(job)"
                />
              </template>
            </v-tooltip>
            <v-tooltip text="编辑" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-pencil-outline"
                  variant="text"
                  size="small"
                  @click="openEdit(job)"
                />
              </template>
            </v-tooltip>
            <v-tooltip text="删除" location="top">
              <template #activator="{ props: tooltipProps }">
                <v-btn
                  v-bind="tooltipProps"
                  icon="mdi-delete-outline"
                  variant="text"
                  size="small"
                  color="error"
                  @click="deleteTarget = job"
                />
              </template>
            </v-tooltip>
          </td>
        </tr>
        <tr v-if="!loading && jobs.length === 0">
          <td colspan="6">
            <div class="empty-hint">
              <v-icon icon="mdi-calendar-plus" size="40" class="mb-3" />
              <div class="text-subtitle-1 mb-1">还没有任务</div>
              <div class="mb-4">创建第一个任务，让调度器替你跑起来。</div>
              <v-btn color="primary" prepend-icon="mdi-plus" @click="openCreate">
                新建任务
              </v-btn>
            </div>
          </td>
        </tr>
      </tbody>
    </v-table>
  </v-card>

  <JobFormDialog v-model="formOpen" :job="editingJob" @saved="handleSaved" />

  <v-dialog v-model="deleteOpen" max-width="440">
    <v-card>
      <v-card-title class="pt-5 px-6">删除任务</v-card-title>
      <v-card-text class="px-6">
        确认删除
        <strong>{{ deleteTarget?.name }}</strong>
        ？该任务的执行记录会一并删除，且无法恢复。
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="deleting" @click="deleteTarget = null">取消</v-btn>
        <v-btn color="error" :loading="deleting" @click="confirmDelete">删除</v-btn>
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

import { jobsApi } from '@/api'
import JobFormDialog from '@/components/JobFormDialog.vue'
import type { JobView } from '@/types'
import { formatDateTime, formatRelative, scheduleLabel } from '@/utils/format'

const jobs = ref<JobView[]>([])
const loading = ref(false)
const error = ref<string | null>(null)
const pendingId = ref<string | null>(null)

const formOpen = ref(false)
const editingJob = ref<JobView | null>(null)

const deleteTarget = ref<JobView | null>(null)
const deleting = ref(false)

const snackbar = reactive({
  open: false,
  message: '',
  color: 'success',
})

const deleteOpen = computed({
  get: () => deleteTarget.value !== null,
  set: (value: boolean) => {
    if (!value) deleteTarget.value = null
  },
})

async function load() {
  loading.value = true
  error.value = null
  try {
    jobs.value = await jobsApi.list()
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

function notify(message: string, color = 'success') {
  snackbar.message = message
  snackbar.color = color
  snackbar.open = true
}

function openCreate() {
  editingJob.value = null
  formOpen.value = true
}

function openEdit(job: JobView) {
  editingJob.value = job
  formOpen.value = true
}

async function handleSaved() {
  deleteTarget.value = null
  await load()
  notify('任务已保存')
}

async function trigger(job: JobView) {
  pendingId.value = job.id
  try {
    await jobsApi.trigger(job.id)
    notify(`已触发「${job.name}」，等待节点认领`)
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
    notify(enabled ? '任务已启用' : '任务已暂停')
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  }
}

async function confirmDelete() {
  if (!deleteTarget.value) return
  deleting.value = true
  try {
    await jobsApi.remove(deleteTarget.value.id)
    deleteTarget.value = null
    await load()
    notify('任务已删除')
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    deleting.value = false
  }
}

onMounted(() => {
  void load()
})
</script>