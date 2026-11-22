<template>
  <v-chip
    :color="meta.color"
    :size="size ?? 'small'"
    variant="tonal"
    :prepend-icon="meta.icon"
    label
  >
    {{ meta.label }}
  </v-chip>
</template>

<script setup lang="ts">
import { computed } from 'vue'

import type { RunStatus } from '@/types'
import { statusMeta } from '@/utils/format'

type ChipSize = 'x-small' | 'small' | 'default' | 'large'

const props = defineProps<{
  status: RunStatus
  size?: ChipSize
}>()

const meta = computed(() => statusMeta(props.status))
</script>