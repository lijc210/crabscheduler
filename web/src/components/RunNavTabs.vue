<script setup lang="ts">
// 执行记录的四类视图共享同一组顶部标签，顺序在此统一定义。
// 回调记录含请求头与请求体（可能带接收端密钥），只对管理员展示。
import { computed } from 'vue'
import { useRoute } from 'vue-router'

import { isAdmin } from '@/api/auth'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const tabs = computed(() => [
  { title: t('定时任务记录'), to: '/runs' },
  { title: t('常驻任务记录'), to: '/daemon-runs' },
  { title: t('工作流任务记录'), to: '/workflow-runs' },
  ...(isAdmin.value ? [{ title: t('回调记录'), to: '/webhook-runs' }] : []),
])

const route = useRoute()

/// 切换标签时保留当前工作空间与筛选条件，避免链接参数被清空。
function target(to: string) {
  return { path: to, query: route.query }
}
</script>

<template>
  <v-tabs class="mb-4" color="primary" :aria-label="$t('执行记录类型')">
    <v-tab v-for="tab in tabs" :key="tab.to" :to="target(tab.to)">{{ tab.title }}</v-tab>
  </v-tabs>
</template>
