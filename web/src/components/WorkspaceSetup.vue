<template>
  <v-card class="surface-card mx-auto" max-width="760" variant="outlined">
    <v-card-title class="settings-card-title">
      <v-avatar color="primary" variant="tonal" size="40"><v-icon icon="mdi-folder-plus-outline" /></v-avatar>
      <div>
        <div class="section-title">{{ $t('创建第一个工作空间') }}</div>
        <div class="text-caption text-medium-emphasis font-weight-regular">{{ $t('实例还没有任何工作空间，创建后它会成为默认空间') }}</div>
      </div>
    </v-card-title>

    <v-card-text>
      <v-alert type="info" variant="tonal" class="mb-4" role="status">{{ $t('工作空间决定任务、脚本、执行记录落在哪套目录，服务端不会替你创建目录。按下面两步填写即可开始使用。') }}</v-alert>

      <ol class="text-body-2 mb-5 setup-steps">
        <li>{{ $t('在服务器上创建脚本目录并确认服务进程可读写，例如') }}<code>mkdir -p /srv/crabscheduler/scripts</code>；
        </li>
        <li>{{ $t('把空间名称和该目录的绝对路径填在下面。') }}</li>
      </ol>

      <v-form @submit.prevent="submit">
        <v-row dense>
          <v-col cols="12" md="6">
            <v-text-field
              v-model="form.name"
              :label="$t('空间名称')"
              :hint="$t('唯一；同时作为接口路径和授权中的空间标识，创建后不可修改')"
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
              :hint="$t('服务器上的绝对路径，例如 /srv/crabscheduler/scripts')"
              persistent-hint
              variant="outlined"
              :disabled="saving"
              required
            />
          </v-col>
        </v-row>
        <div class="d-flex mt-4">
          <v-spacer />
          <v-btn type="submit" color="primary" variant="flat" :loading="saving" :disabled="!valid">{{ $t('创建并进入控制台') }}</v-btn>
        </div>
      </v-form>
    </v-card-text>
  </v-card>

  <v-snackbar v-model="snackbar" :color="snackbarColor" :timeout="4000" location="bottom">
    {{ snackbarText }}
  </v-snackbar>
</template>

<script setup lang="ts">
import { computed, reactive, ref } from 'vue'

import { workspacesApi } from '@/api/workspaces'
import { ApiError } from '@/api/client'
import type { CreateWorkspaceRequest } from '@/types'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const emit = defineEmits<{
  created: []
}>()

const saving = ref(false)
const form = reactive<CreateWorkspaceRequest>({ name: 'default', scriptRoot: '' })

const snackbar = ref(false)
const snackbarText = ref('')
const snackbarColor = ref<'success' | 'error'>('success')

function notify(message: string, color: 'success' | 'error') {
  snackbarText.value = message
  snackbarColor.value = color
  snackbar.value = true
}

const valid = computed(
  () =>
    form.name.trim().length > 0 &&
    form.name.trim().length <= 64 &&
    !form.name.trim().startsWith('.') &&
    !/[\\/]|[\u0000-\u001f]/.test(form.name.trim()) &&
    form.scriptRoot.trim().length > 0,
)

async function submit() {
  if (!valid.value) return
  saving.value = true
  try {
    await workspacesApi.create({
      name: form.name.trim(),
      scriptRoot: form.scriptRoot.trim(),
    })
    notify(t('工作空间已创建'), 'success')
    emit('created')
  } catch (err) {
    if (err instanceof ApiError && err.status === 403) {
      notify(t('只有管理员能创建空间，请联系管理员完成初始化'), 'error')
    } else {
      notify(err instanceof Error ? err.message : t('创建工作空间失败'), 'error')
    }
  } finally {
    saving.value = false
  }
}
</script>

<style scoped>
.setup-steps {
  padding-left: 20px;
}

.setup-steps li + li {
  margin-top: 6px;
}
</style>
