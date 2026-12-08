<template>
  <div>
    <div class="panel-toolbar">
      <div class="text-body-2 text-medium-emphasis">{{ $t('为普通用户设置读写权限，以及可访问的工作空间和执行节点。') }}</div>
      <v-btn color="primary" prepend-icon="mdi-account-plus-outline" :disabled="loading || !!error"
        @click="open('create')">{{ $t('新建用户') }}</v-btn>
    </div>

    <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">
      {{ error }} <v-btn variant="text" @click="load">{{ $t('重试') }}</v-btn>
    </v-alert>
    <v-progress-linear v-if="loading" indeterminate color="primary" />
    <v-card v-else class="surface-card">
      <v-card-text v-if="users.length === 0">{{ $t('还没有普通用户。') }}</v-card-text>
      <v-list v-else lines="two" class="bg-transparent">
        <v-list-item v-for="user in users" :key="user.username" :title="user.username"
          :subtitle="(user.enabled ? $t('已启用') : $t('已停用')) + ' · ' + (user.canWrite ? $t('读写') : $t('只读'))">
          <div class="text-caption text-medium-emphasis break-anywhere">
            {{ user.workspaceIds.length ? $t('工作空间：') + user.workspaceIds.join('、') : $t('未授权工作空间') }}
          </div>
          <div class="text-caption text-medium-emphasis break-anywhere">
            {{ user.agentIds.length || user.agentLabels.length
              ? $t('节点：') + user.agentIds.length + $t(' 个 · 标签：') + (user.agentLabels.map(label => `${label.key}=${label.value}`).join('、') || $t('无'))
              : $t('节点：所选工作空间内全部节点') }}
          </div>
          <template #append>
            <v-menu>
              <template #activator="{ props }">
                <v-btn v-bind="props" icon="mdi-dots-vertical" variant="text" :aria-label="user.username + $t(' 的操作')" />
              </template>
              <v-list>
                <v-list-item :title="$t('编辑权限')" @click="open('grants', user)" />
                <v-list-item :title="$t('重置密码')" @click="open('password', user)" />
                <v-list-item :title="user.enabled ? $t('停用账号') : $t('启用账号')" @click="open('toggle', user)" />
                <v-list-item :title="$t('删除账号')" @click="open('remove', user)" />
              </v-list>
            </v-menu>
          </template>
        </v-list-item>
      </v-list>
    </v-card>

    <v-dialog :model-value="!!operation" max-width="640" :persistent="busy"
      @update:model-value="value => { if (!value) close() }">
      <v-card>
        <v-form @submit.prevent="save">
          <v-card-title>{{ title }}</v-card-title>
          <v-card-text>
            <v-alert v-if="dialogError" type="error" variant="tonal" class="mb-4" role="alert">{{ dialogError }}</v-alert>
            <v-text-field v-if="operation === 'create'" v-model="username" :label="$t('用户名')" autocomplete="off"
              required maxlength="64" variant="outlined" />
            <p v-if="target" class="mb-3 break-anywhere">{{ $t('用户：') }} {{ target.username }}</p>
            <v-text-field v-if="operation === 'create' || operation === 'password'" v-model="password" :label="$t('新密码')"
              type="password" autocomplete="new-password" required maxlength="256" variant="outlined"
               :hint="$t('12–256 字节')" persistent-hint />
            <template v-if="operation === 'create' || operation === 'grants'">
              <v-select v-model="canWrite" :label="$t('权限')" :items="roles" variant="outlined" class="mt-4" />
              <v-select v-model="workspaceIds" :items="availableIds" :label="$t('授权工作空间')" multiple chips
                closable-chips variant="outlined" :hint="$t('未选择空间时，该账号不能访问任何空间。')" persistent-hint />
              <v-select v-model="agentIds" :items="agentOptions" :label="$t('授权执行节点')" multiple chips
                closable-chips variant="outlined" class="mt-4"
                :hint="$t('不选节点和标签时，用户可见所选工作空间内全部节点。')" persistent-hint />
              <v-select v-model="agentLabelValues" :items="labelOptions" :label="$t('授权 Agent 标签')" multiple chips
                closable-chips variant="outlined" class="mt-4"
                :hint="$t('匹配所选任一标签的节点也会显示；节点授权与标签授权为并集。')" persistent-hint />
              <p v-if="canWrite" class="text-caption mt-3">{{ $t('读写用户可修改任务和脚本，并在执行节点运行命令。请仅授予可信人员。') }}</p>
              <p v-if="operation === 'grants'" class="text-caption mt-2">{{ $t('保存后，该用户需要重新登录。') }}</p>
            </template>
            <p v-if="operation === 'remove'">{{ $t('删除后无法恢复，该用户的已登录会话也会失效。') }}</p>
            <p v-if="operation === 'toggle' && target?.enabled">{{ $t('停用后，此用户无法登录，已有会话也会失效。') }}</p>
          </v-card-text>
          <v-card-actions>
            <v-spacer />
            <v-btn :disabled="busy" @click="close">{{ $t('取消') }}</v-btn>
            <v-btn type="submit" :color="operation === 'remove' ? 'error' : 'primary'" :loading="busy">{{ $t('确认') }}</v-btn>
          </v-card-actions>
        </v-form>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'

import { usersApi } from '@/api/auth'
import { globalApi } from '@/api/client'
import type { AgentAccessOptions, AgentLabelGrant, ConsoleUser, WorkspaceCatalog } from '@/types'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
type Operation = 'create' | 'grants' | 'password' | 'toggle' | 'remove'
const users = ref<ConsoleUser[]>([])
const loading = ref(true)
const error = ref('')
const operation = ref<Operation | null>(null)
const target = ref<ConsoleUser>()
const username = ref('')
const password = ref('')
const canWrite = ref(false)
const workspaceIds = ref<string[]>([])
const availableIds = ref<string[]>([])
const agentIds = ref<string[]>([])
const agentAccessOptions = ref<AgentAccessOptions>({ agents: [], labels: [] })
const agentLabelValues = ref<string[]>([])
const roles = computed(() => [{ title: t('只读'), value: false }, { title: t('读写'), value: true }])
const dialogError = ref('')
const busy = ref(false)

const agentOptions = computed(() => agentAccessOptions.value.agents.map(agent => ({
  title: `${agent.name} · ${agent.hostname}`,
  value: agent.id,
})))
const labelOptions = computed(() => agentAccessOptions.value.labels.map(label => ({
  title: `${label.key}=${label.value}`,
  value: JSON.stringify(label),
})))

const title = computed(() => {
  if (operation.value === 'create') return t('新建用户')
  if (operation.value === 'grants') return t('编辑权限')
  if (operation.value === 'password') return t('重置密码')
  if (operation.value === 'remove') return t('删除账号')
  return target.value?.enabled ? t('停用账号') : t('启用账号')
})

async function load() {
  loading.value = true
  error.value = ''
  try {
    const [list, catalog, options] = await Promise.all([
      usersApi.list(), globalApi.get<WorkspaceCatalog>('/workspaces'), usersApi.agentOptions(),
    ])
    users.value = list
    availableIds.value = catalog.ids
    agentAccessOptions.value = options
  } catch (err) {
    error.value = err instanceof Error ? err.message : t('读取用户失败')
  } finally {
    loading.value = false
  }
}

function open(action: Operation, user?: ConsoleUser) {
  target.value = user
  username.value = ''
  password.value = ''
  canWrite.value = user?.canWrite ?? false
  workspaceIds.value = user?.workspaceIds.filter(id => availableIds.value.includes(id)) ?? []
  agentIds.value = user?.agentIds ?? []
  agentLabelValues.value = (user?.agentLabels ?? []).map(label => JSON.stringify(label))
  dialogError.value = ''
  operation.value = action
}

function close() {
  if (busy.value) return
  operation.value = null
  password.value = ''
}

async function save() {
  const user = target.value
  if (busy.value || !operation.value || (operation.value !== 'create' && !user)) return
  busy.value = true
  dialogError.value = ''
  try {
    const agentLabels: AgentLabelGrant[] = agentLabelValues.value.flatMap(value => {
      try {
        const parsed = JSON.parse(value) as AgentLabelGrant
        return typeof parsed.key === 'string' && typeof parsed.value === 'string' ? [parsed] : []
      } catch {
        return []
      }
    })
    const grants = {
      canWrite: canWrite.value,
      workspaceIds: workspaceIds.value,
      agentIds: agentIds.value,
      agentLabels,
    }
    if (operation.value === 'create') await usersApi.create(username.value, password.value, grants)
    else if (user && operation.value === 'grants') await usersApi.update(user.username, grants)
    else if (user && operation.value === 'password') await usersApi.update(user.username, { password: password.value })
    else if (user && operation.value === 'toggle') await usersApi.update(user.username, { enabled: !user.enabled })
    else if (user) await usersApi.remove(user.username)
    operation.value = null
    password.value = ''
    await load()
  } catch (err) {
    dialogError.value = err instanceof Error ? err.message : t('用户操作失败')
  } finally {
    busy.value = false
  }
}

onMounted(load)
</script>

<style scoped>
.panel-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
  justify-content: space-between;
  margin-bottom: 12px;
}
</style>
