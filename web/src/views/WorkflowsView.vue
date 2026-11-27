<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">工作流管理</h1>
      <div class="page-subtitle">按顺序运行多个任务；仅工作流设置启动计划，步骤任务成功后自动解锁下一步</div>
    </div>
    <v-btn v-if="canWriteWorkspace" color="primary" prepend-icon="mdi-plus" @click="openCreate">
      新建工作流
    </v-btn>
  </div>

  <v-tabs class="mb-4" color="primary" aria-label="任务类型">
    <v-tab to="/jobs">任务管理</v-tab>
    <v-tab to="/workflows">工作流管理</v-tab>
  </v-tabs>

  <v-alert v-if="error" type="error" variant="tonal" class="mb-5" closable @click:close="error = ''">
    {{ error }}
  </v-alert>

  <v-card class="surface-card">
    <ResponsiveTable label="工作流列表">
      <thead>
        <tr>
          <th class="text-left">工作流</th>
          <th class="text-left">启动计划</th>
          <th class="text-left">执行步骤</th>
          <th class="text-left">下次运行</th>
          <th class="text-left">状态</th>
          <th class="text-right">操作</th>
        </tr>
      </thead>
      <tbody role="rowgroup">
        <tr v-for="workflow in workflows" :key="workflow.id" role="row">
          <td role="cell" data-label="工作流">
            <div class="font-weight-medium">{{ workflow.name }}</div>
            <div class="text-caption text-medium-emphasis">{{ workflow.description || workflow.id.slice(0, 8) }}</div>
          </td>
          <td role="cell" data-label="启动计划" class="text-medium-emphasis">
            {{ scheduleText(workflow) }}
          </td>
          <td role="cell" data-label="执行步骤">
            <div class="d-flex flex-wrap align-center ga-1">
              <template v-for="(name, index) in workflow.stepJobNames" :key="`${workflow.id}-${index}`">
                <v-chip size="small" variant="tonal">{{ index + 1 }}. {{ name }}</v-chip>
                <v-icon v-if="index < workflow.stepJobNames.length - 1" icon="mdi-arrow-right" size="14" />
              </template>
              <span v-if="!workflow.stepJobNames.length" class="text-medium-emphasis">无步骤</span>
            </div>
          </td>
          <td role="cell" data-label="下次运行" class="text-medium-emphasis">
            {{ workflow.enabled ? formatDateTime(workflow.nextRunAt) : '—' }}
          </td>
          <td role="cell" data-label="状态">
            <v-chip :color="workflow.enabled ? 'success' : 'grey'" size="small" variant="tonal">
              {{ workflow.enabled ? '已启用' : '已暂停' }}
            </v-chip>
          </td>
          <td role="cell" data-label="操作" class="text-right">
            <div class="d-flex justify-end ga-1">
              <v-btn v-if="canWriteWorkspace" icon="mdi-play" size="small" variant="text"
                :loading="pendingId === workflow.id" :aria-label="`立即运行 ${workflow.name}`"
                title="立即运行" @click="trigger(workflow)" />
              <v-btn v-if="canWriteWorkspace" icon="mdi-pencil-outline" size="small" variant="text"
                :aria-label="`编辑 ${workflow.name}`" title="编辑" @click="openEdit(workflow)" />
              <v-btn v-if="canWriteWorkspace" icon="mdi-delete-outline" size="small" variant="text" color="error"
                :aria-label="`删除 ${workflow.name}`" title="删除" @click="deleteTarget = workflow" />
            </div>
          </td>
        </tr>
        <tr v-if="!loading && workflows.length === 0" role="row">
          <td colspan="6" role="cell">
            <div class="empty-hint">还没有工作流。创建工作流后，按顺序添加已有任务作为步骤。</div>
          </td>
        </tr>
      </tbody>
    </ResponsiveTable>
    <v-card-text v-if="loading" class="text-center text-medium-emphasis">正在加载工作流…</v-card-text>
  </v-card>

  <WorkflowFormDialog v-model="formOpen" :workflow="editingWorkflow" @saved="load" />

  <v-dialog v-model="deleteOpen" max-width="440">
    <v-card>
      <v-card-title class="pt-5 px-6">删除工作流</v-card-title>
      <v-card-text>确认删除「{{ deleteTarget?.name }}」？工作流记录会保留，步骤任务将恢复为普通任务。</v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" :disabled="deleting" @click="deleteTarget = null">取消</v-btn>
        <v-btn color="error" :loading="deleting" @click="removeWorkflow">删除</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-snackbar v-model="notice.open" :color="notice.color" timeout="3000" location="bottom right">
    {{ notice.message }}
  </v-snackbar>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'

import { canWriteWorkspace } from '@/api/auth'
import { workflowsApi } from '@/api'
import WorkflowFormDialog from '@/components/WorkflowFormDialog.vue'
import ResponsiveTable from '@/components/ResponsiveTable.vue'
import type { WorkflowView } from '@/types'
import { formatDateTime, scheduleText } from '@/utils/format'

const workflows = ref<WorkflowView[]>([])
const loading = ref(false)
const error = ref('')
const pendingId = ref<string | null>(null)
const formOpen = ref(false)
const editingWorkflow = ref<WorkflowView | null>(null)
const deleteTarget = ref<WorkflowView | null>(null)
const deleting = ref(false)
const deleteOpen = computed({
  get: () => deleteTarget.value !== null,
  set: (visible: boolean) => { if (!visible) deleteTarget.value = null },
})
const notice = ref({ open: false, message: '', color: 'success' })

function notify(message: string, color = 'success') {
  notice.value = { open: true, message, color }
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    workflows.value = await workflowsApi.list()
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

function openCreate() {
  editingWorkflow.value = null
  formOpen.value = true
}

function openEdit(workflow: WorkflowView) {
  editingWorkflow.value = workflow
  formOpen.value = true
}

async function trigger(workflow: WorkflowView) {
  pendingId.value = workflow.id
  try {
    const result = await workflowsApi.trigger(workflow.id)
    notify(`已触发「${workflow.name}」，工作流记录 ${result.workflowRunId.slice(0, 8)}`)
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    pendingId.value = null
  }
}

async function removeWorkflow() {
  if (!deleteTarget.value) return
  deleting.value = true
  try {
    await workflowsApi.remove(deleteTarget.value.id)
    deleteTarget.value = null
    await load()
    notify('工作流已删除')
  } catch (err) {
    notify(err instanceof Error ? err.message : String(err), 'error')
  } finally {
    deleting.value = false
  }
}

onMounted(load)
</script>
