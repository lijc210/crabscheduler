<template>
  <div>
    <v-alert type="info" variant="tonal" class="mb-4" role="status">
      工作空间保存在数据库中。空间名称必须唯一，同时也是空间在接口和授权中的标识；
      创建时会检查脚本目录在服务器上是否已存在，服务进程必须能读写该目录。
    </v-alert>

    <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
    <v-progress-linear v-if="loading" color="primary" indeterminate />

    <v-table v-else class="surface-card mb-5">
      <thead>
        <tr>
          <th>ID</th>
          <th>空间名称</th>
          <th>脚本目录</th>
          <th>默认</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="workspace in workspaces" :key="workspace.id">
          <td>{{ workspace.id }}</td>
          <td><code>{{ workspace.name }}</code></td>
          <td><code>{{ workspace.scriptRoot }}</code></td>
          <td>{{ workspace.isDefault ? '是' : '否' }}</td>
        </tr>
        <tr v-if="!workspaces.length">
          <td colspan="4" class="text-medium-emphasis">暂无工作空间</td>
        </tr>
      </tbody>
    </v-table>

    <v-card class="surface-card" variant="outlined">
      <v-card-title class="settings-card-title">
        <v-avatar color="primary" variant="tonal" size="40"><v-icon icon="mdi-folder-plus-outline" /></v-avatar>
        <div>
          <div class="section-title">创建工作空间</div>
          <div class="text-caption text-medium-emphasis font-weight-regular">
            路径必须是服务器上已存在的目录，且服务进程有读写权限
          </div>
        </div>
      </v-card-title>
      <v-form @submit.prevent="submit">
        <v-card-text>
          <v-row dense>
            <v-col cols="12" md="6">
              <v-text-field
                v-model="form.name"
                label="空间名称"
                hint="唯一；同时作为接口路径和授权中的空间标识，创建后不可修改"
                persistent-hint
                variant="outlined"
                :disabled="saving"
                required
              />
            </v-col>
            <v-col cols="12" md="6">
              <v-text-field
                v-model="form.scriptRoot"
                label="脚本目录"
                hint="服务器上的绝对路径，例如 /app/scripts/ops"
                persistent-hint
                variant="outlined"
                :disabled="saving"
                required
              />
            </v-col>
          </v-row>
        </v-card-text>
        <v-card-actions class="px-4 pb-4">
          <v-spacer />
          <v-btn type="submit" color="primary" variant="flat" :loading="saving" :disabled="!valid">创建空间</v-btn>
        </v-card-actions>
      </v-form>
    </v-card>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'

import { workspacesApi } from '@/api/workspaces'
import type { CreateWorkspaceRequest, WorkspaceInfo } from '@/types'

const emit = defineEmits<{
  notify: [message: string, color?: 'success' | 'error']
}>()

const workspaces = ref<WorkspaceInfo[]>([])
const loading = ref(false)
const saving = ref(false)
const error = ref('')
const form = reactive<CreateWorkspaceRequest>({ name: '', scriptRoot: '' })

const valid = computed(
  () =>
    form.name.trim().length > 0 &&
    form.name.trim().length <= 64 &&
    !form.name.trim().startsWith('.') &&
    !/[\\/]|[\u0000-\u001f]/.test(form.name.trim()) &&
    form.scriptRoot.trim().length > 0,
)

async function load() {
  loading.value = true
  error.value = ''
  try {
    workspaces.value = await workspacesApi.list()
  } catch (err) {
    error.value = err instanceof Error ? err.message : '加载工作空间失败'
  } finally {
    loading.value = false
  }
}

async function submit() {
  if (!valid.value) return
  saving.value = true
  error.value = ''
  try {
    await workspacesApi.create({
      name: form.name.trim(),
      scriptRoot: form.scriptRoot.trim(),
    })
    form.name = ''
    form.scriptRoot = ''
    await load()
    emit('notify', '工作空间已创建')
    // 控制器据此重新解析当前空间：首个空间创建后控制台无需刷新即可进入。
    window.dispatchEvent(new Event('cs-workspaces-changed'))
  } catch (err) {
    emit('notify', err instanceof Error ? err.message : '创建工作空间失败', 'error')
  } finally {
    saving.value = false
  }
}

onMounted(load)
</script>
