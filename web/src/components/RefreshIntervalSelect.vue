<template>
  <v-select v-model="seconds" :items="refreshIntervalOptions" :label="$t('页面刷新间隔')"
    density="compact" variant="outlined" hide-details class="refresh-select" />
</template>

<script setup lang="ts">
import { refreshIntervalOptions } from '@/composables/useAutoRefresh'

const seconds = defineModel<number>({ required: true })
</script>

<style scoped>
.refresh-select {
  flex: 0 0 160px;
}
</style>
