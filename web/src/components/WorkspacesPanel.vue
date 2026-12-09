<template>
  <div>
    <v-alert type="info" variant="tonal" class="mb-4" role="status">
      {{ $t('工作空间保存在数据库中。空间名称必须唯一，同时也是空间在接口和授权中的标识；') }}
      {{ $t('创建时会检查脚本目录在服务器上是否已存在，服务进程必须能读写该目录。') }}
    </v-alert>

    <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
    <v-progress-linear v-if="loading" color="primary" indeterminate />

    <v-table v-else class="surface-card mb-5">
      <thead>
        <tr>
          <th>ID</th>
          <th>{{ $t('空间名称') }}</th>
          <th>{{ $t('脚本目录') }}</th>
          <th>{{ $t('默认') }}</th>
          <th class="text-right">{{ $t('操作') }}</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="workspace in workspaces" :key="workspace.id">
          <td>{{ workspace.id }}</td>
          <td><code>{{ workspace.name }}</code></td>
          <td><code>{{ workspace.scriptRoot }}</code></td>
          <td>{{ workspace.isDefault ? $t('是') : $t('否') }}</td>
          <td class="text-right">
            <v-btn
              size="small"
              variant="text"
              color="primary"
              prepend-icon="mdi-pencil-outline"
              @click="openEdit(workspace)"
            >{{ $t('编辑') }}</v-btn>
          </td>
        </tr>
        <tr v-if="!workspaces.length">
          <td colspan="5" class="text-medium-emphasis">{{ $t('暂无工作空间') }}</td>
        </tr>
      </tbody>
    </v-table>

    <v-card class="surface-card" variant="outlined">
      <v-card-title class="settings-card-title">
        <v-avatar color="primary" variant="tonal" size="40"><v-icon icon="mdi-folder-plus-outline" /></v-avatar>
        <div>
          <div class="section-title">{{ $t('创建工作空间') }}</div>
          <div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('路径必须是服务器上已存在的目录，且服务进程有读写权限') }}</div>
        </div>
      </v-card-title>
      <v-form @submit.prevent="submit">
        <v-card-text>
          <v-row dense>
            <v-col cols="12" md="6">
              <v-text-field
                v-model="form.name"
                :label="$t('空间名称')"
                :hint="$t('唯一；同时作为接口路径和授权中的空间标识，创建后仍可修改')"
                persistent-hint
                variant="outlined"
                :disabled="saving"
                required
              />
            </v-col>
            <v-col cols="12" md="6">
              <v-text-field
                v-model="form.scriptRoot"
                :label="$t('脚本目录')"
                :hint="$t('服务器上的绝对路径，例如 /app/scripts/ops')"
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
          <v-btn type="submit" color="primary" variant="flat" :loading="saving" :disabled="!valid">{{ $t('创建空间') }}</v-btn>
        </v-card-actions>
      </v-form>
    </v-card>

    <v-dialog v-model="editing" max-width="560">
      <v-card>
        <v-card-title class="settings-card-title">
          <v-avatar color="primary" variant="tonal" size="40"><v-icon icon="mdi-pencil-outline" /></v-avatar>
          <div>
            <div class="section-title">{{ $t('编辑工作空间') }}</div>
            <div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('修改后立即生效：该空间的调度与 Webhook 投递会按新配置重启') }}</div>
          </div>
        </v-card-title>
        <v-card-text>
          <v-text-field
            v-model="editForm.name"
            :label="$t('空间名称')"
            :rules="[nameRule]"
            variant="outlined"
            :disabled="editSaving"
            autofocus
          />
          <v-text-field
            v-model="editForm.scriptRoot"
            :label="$t('脚本目录')"
            :hint="$t('服务器上的绝对路径；必须已存在且不与其他空间重叠')"
            persistent-hint
            variant="outlined"
            class="mt-4"
            :disabled="editSaving"
          />
          <v-switch
            :model-value="editTarget?.isDefault ?? false"
            :label="$t('默认空间')"
            color="primary"
            class="mt-2"
            hide-details
            readonly
            disabled
          />
          <div class="text-caption text-medium-emphasis mt-1">
            {{ $t('默认空间的数据存放在主数据库，切换默认需要迁移两个库的全部任务数据，') }}
            {{ $t('因此这里只读；如需调整请通过部署配置处理。') }}
          </div>
        </v-card-text>
        <v-card-actions class="px-4 pb-4">
          <v-spacer />
          <v-btn variant="text" :disabled="editSaving" @click="editing = false">{{ $t('取消') }}</v-btn>
          <v-btn
            color="primary"
            variant="flat"
            :loading="editSaving"
            :disabled="!editValid || !editDirty"
            @click="saveEdit"
          >{{ $t('保存') }}</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'

import { workspacesApi } from '@/api/workspaces'
import type { CreateWorkspaceRequest, WorkspaceInfo } from '@/types'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const emit = defineEmits<{
  notify: [message: string, color?: 'success' | 'error']
}>()

const workspaces = ref<WorkspaceInfo[]>([])
const loading = ref(false)
const saving = ref(false)
const error = ref('')
const form = reactive<CreateWorkspaceRequest>({ name: '', scriptRoot: '' })

const editing = ref(false)
const editTarget = ref<WorkspaceInfo | null>(null)
const editSaving = ref(false)
const editForm = reactive({ name: '', scriptRoot: '' })

function isValidName(value: string) {
  const trimmed = value.trim()
  return (
    trimmed.length > 0 &&
    trimmed.length <= 64 &&
    !trimmed.startsWith('.') &&
    !/[\\/]|[\u0000-\u001f]/.test(trimmed)
  )
}

const nameRule = (value: string) =>
  isValidName(value) || t('不能为空、不能以 . 开头、不能包含 / \\ 或控制字符，最长 64 个字符')

const valid = computed(() => isValidName(form.name) && form.scriptRoot.trim().length > 0)

const editValid = computed(
  () => isValidName(editForm.name) && editForm.scriptRoot.trim().length > 0,
)

const editDirty = computed(() => {
  const target = editTarget.value
  if (!target) return false
  return (
    editForm.name.trim() !== target.name || editForm.scriptRoot.trim() !== target.scriptRoot
  )
})

async function load() {
  loading.value = true
  error.value = ''
  try {
    workspaces.value = await workspacesApi.list()
  } catch (err) {
    error.value = err instanceof Error ? err.message : t('加载工作空间失败')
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
    emit('notify', t('工作空间已创建'))
    // 控制器据此重新解析当前空间：首个空间创建后控制台无需刷新即可进入。
    window.dispatchEvent(new Event('cs-workspaces-changed'))
  } catch (err) {
    emit('notify', err instanceof Error ? err.message : t('创建工作空间失败'), 'error')
  } finally {
    saving.value = false
  }
}

function openEdit(workspace: WorkspaceInfo) {
  editTarget.value = workspace
  editForm.name = workspace.name
  editForm.scriptRoot = workspace.scriptRoot
  editing.value = true
}

async function saveEdit() {
  const target = editTarget.value
  if (!target || !editValid.value || !editDirty.value) return
  editSaving.value = true
  try {
    await workspacesApi.update(target.name, {
      name: editForm.name.trim(),
      scriptRoot: editForm.scriptRoot.trim(),
    })
    editing.value = false
    await load()
    emit('notify', t('工作空间已更新'))
    // 改名后当前空间标识也会变，让控制器重新解析一次。
    window.dispatchEvent(new Event('cs-workspaces-changed'))
  } catch (err) {
    emit('notify', err instanceof Error ? err.message : t('更新工作空间失败'), 'error')
  } finally {
    editSaving.value = false
  }
}

onMounted(load)
</script>
