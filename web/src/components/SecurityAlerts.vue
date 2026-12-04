<template>
  <div v-if="warnings.length" class="security-alerts">
    <v-alert
      v-for="warning in warnings"
      :key="warning"
      type="warning"
      variant="tonal"
      density="compact"
      class="mb-2"
    >
      {{ warning }}
    </v-alert>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'

import { securityApi } from '@/api'
import type { ConsoleSecurity } from '@/types'

// 每个页面都会挂载一次，这组信息不变，缓存一个请求即可。
let pending: Promise<ConsoleSecurity> | undefined

const security = ref<ConsoleSecurity | null>(null)
const warnings = computed(() => security.value?.warnings ?? [])

onMounted(async () => {
  pending ??= securityApi.get()
  try {
    security.value = await pending
  } catch {
    // 取不到就不打扰：这是提示，不影响主流程；下次挂载再试。
    pending = undefined
  }
})
</script>
