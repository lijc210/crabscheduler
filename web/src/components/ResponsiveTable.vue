<template>
  <v-table :density="density" class="responsive-table" hover>
    <template #wrapper>
      <div class="v-table__wrapper">
        <table role="table" :aria-label="label">
          <slot />
        </table>
      </div>
    </template>
  </v-table>
</template>

<script setup lang="ts">
withDefaults(defineProps<{
  label: string
  density?: 'comfortable' | 'compact'
}>(), { density: 'comfortable' })
</script>
