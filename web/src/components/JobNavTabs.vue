<script setup lang="ts">import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
const { t } = useI18n()

// 任务列表、常驻任务与工作流列表共享同一组顶部标签，顺序在此统一定义。
const tabs = computed(() => [
  { title: t('定时任务'), to: '/jobs' },
  { title: t('常驻任务'), to: '/daemons' },
  { title: t('工作流任务'), to: '/workflows' },
])
</script>

<template>
  <v-tabs class="mb-4" color="primary" :aria-label="$t('任务类型')">
    <v-tab v-for="tab in tabs" :key="tab.to" :to="tab.to">{{ tab.title }}</v-tab>
  </v-tabs>
</template>
