<template>
  <v-main class="d-flex align-center">
    <v-container class="login-page pa-4">
      <v-card class="surface-card pa-3 pa-sm-5" rounded="lg">
        <v-card-title><h1 class="text-h6">{{ $t('登录 Crabscheduler') }}</h1></v-card-title>
        <v-form @submit.prevent="submit">
          <v-card-text>
            <SecurityAlerts class="mb-2" />
            <v-alert v-if="error" type="error" variant="tonal" class="mb-4" role="alert">{{ error }}</v-alert>
            <v-text-field v-model="username" :label="$t('用户名')" name="username" autocomplete="username"
              required maxlength="64" variant="outlined" />
            <v-text-field v-model="password" :label="$t('密码')" name="password" type="password"
              autocomplete="current-password" required maxlength="256" variant="outlined" hide-details />
          </v-card-text>
          <v-card-actions class="px-4 pb-4">
            <v-btn type="submit" block color="primary" variant="flat" :loading="loading">{{ $t('登录') }}</v-btn>
          </v-card-actions>
        </v-form>
      </v-card>
    </v-container>
  </v-main>
</template>

<script setup lang="ts">
import { ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { login } from '@/api/auth'
import SecurityAlerts from '@/components/SecurityAlerts.vue'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const route = useRoute()
const router = useRouter()
const username = ref('')
const password = ref('')
const loading = ref(false)
const error = ref('')

async function submit() {
  if (loading.value) return
  loading.value = true
  error.value = ''
  try {
    await login(username.value, password.value)
    const next = route.query.next
    const safe = typeof next === 'string' && next.startsWith('/') && !next.startsWith('//') && !next.includes('\\')
    await router.replace(safe ? next : '/')
  } catch (err) {
    error.value = err instanceof Error ? err.message : t('登录失败')
  } finally {
    password.value = ''
    loading.value = false
  }
}
</script>

<style scoped>
.login-page { max-width: 460px; }
</style>
