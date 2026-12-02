<script setup lang="ts">
// 执行记录的三类视图共享同一组顶部标签，顺序在此统一定义。
import { useRoute } from 'vue-router'

const tabs = [
  { title: '定时任务记录', to: '/runs' },
  { title: '常驻任务记录', to: '/daemon-runs' },
  { title: '工作流任务记录', to: '/workflow-runs' },
]

const route = useRoute()

/// 切换标签时保留当前工作空间与筛选条件，避免链接参数被清空。
function target(to: string) {
  return { path: to, query: route.query }
}
</script>

<template>
  <v-tabs class="mb-4" color="primary" aria-label="执行记录类型">
    <v-tab v-for="tab in tabs" :key="tab.to" :to="target(tab.to)">{{ tab.title }}</v-tab>
  </v-tabs>
</template>
