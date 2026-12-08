<template>
  <v-menu location="bottom end">
    <template #activator="{ props }">
      <v-btn v-bind="props" icon="mdi-dots-vertical" variant="text" size="small"
        :aria-label="agent.name + $t('：更多操作')" :title="$t('更多操作')" />
    </template>
    <v-list density="compact">
      <v-list-item :title="$t('修改并发容量')" prepend-icon="mdi-tune-variant" @click="emit('capacity')" />
      <v-list-item :title="agent.acceptsTasks ? '停止接收新任务' : '恢复接收任务'"
        :prepend-icon="agent.acceptsTasks ? 'mdi-pause-circle-outline' : 'mdi-play-circle-outline'"
        @click="emit('toggle')" />
      <v-list-item :title="$t('清理退役节点')" prepend-icon="mdi-delete-outline"
        :disabled="agent.status !== 'offline'"
        :subtitle="agent.status !== 'offline' ? '先停止 Agent 并等待离线' : undefined"
        @click="emit('retire')" />
    </v-list>
  </v-menu>
</template>

<script setup lang="ts">
import type { Agent } from '@/types'

defineProps<{ agent: Agent }>()
const emit = defineEmits<{ capacity: []; toggle: []; retire: [] }>()
</script>
