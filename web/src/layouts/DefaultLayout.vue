<template>
  <v-navigation-drawer permanent width="248" class="app-drawer">
    <div class="brand">
      <span class="brand-mark">🦀</span>
      <div>
        <div class="brand-name">Crabscheduler</div>
        <div class="brand-sub">分布式任务调度</div>
      </div>
    </div>

    <v-divider class="mx-4" />

    <v-list nav density="comfortable" class="mt-2">
      <v-list-item
        v-for="item in navItems"
        :key="item.to"
        :to="item.to"
        :exact="item.to === '/'"
        :prepend-icon="item.icon"
        :title="item.title"
        color="primary"
      />
    </v-list>

    <template #append>
      <div class="drawer-footer">
        <div class="d-flex align-center ga-2 text-caption">
          <v-icon icon="mdi-package-variant-closed" size="14" />
          <span>v0.1.0</span>
        </div>
        <div class="text-caption text-medium-emphasis mt-1">Rust · Vue · Vuetify</div>
      </div>
    </template>
  </v-navigation-drawer>

  <v-app-bar flat density="comfortable" class="app-bar">
    <v-app-bar-title class="text-subtitle-1 font-weight-medium">
      {{ currentTitle }}
    </v-app-bar-title>
    <v-spacer />
    <v-chip
      prepend-icon="mdi-api"
      variant="tonal"
      size="small"
      color="secondary"
      class="mr-3 d-none d-sm-flex"
    >
      /api/v1
    </v-chip>

    <v-btn-toggle
      :model-value="themeMode"
      mandatory
      divided
      density="comfortable"
      variant="text"
      color="primary"
      class="theme-toggle"
      aria-label="切换主题"
      @update:model-value="handleThemeChange"
    >
      <v-btn
        v-for="option in themeOptions"
        :key="option.value"
        :value="option.value"
        :aria-label="option.label"
        :aria-pressed="themeMode === option.value"
        size="small"
      >
        <v-icon :icon="option.icon" size="18" />
        <v-tooltip activator="parent" location="bottom">{{ option.label }}</v-tooltip>
      </v-btn>
    </v-btn-toggle>
  </v-app-bar>

  <v-main class="app-main">
    <v-container fluid class="pa-6">
      <router-view />
    </v-container>
  </v-main>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useRoute } from 'vue-router'

import { useAppTheme } from '@/composables/useTheme'
import { isThemeMode } from '@/theme'

const route = useRoute()

const { mode: themeMode, options: themeOptions, setMode } = useAppTheme()

function handleThemeChange(value: unknown): void {
  if (isThemeMode(value)) setMode(value)
}

const currentTitle = computed(() =>
  typeof route.meta.title === 'string' ? route.meta.title : 'Crabscheduler',
)

const navItems = [
  { title: '总览', icon: 'mdi-view-dashboard-outline', to: '/' },
  { title: '任务管理', icon: 'mdi-calendar-clock-outline', to: '/jobs' },
  { title: '脚本管理', icon: 'mdi-file-code-outline', to: '/scripts' },
  { title: '执行记录', icon: 'mdi-history', to: '/runs' },
  { title: '执行节点', icon: 'mdi-server-network', to: '/agents' },
]
</script>

<style scoped>
.app-drawer {
  border-right: 1px solid var(--app-divider);
}

.brand {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 22px 20px 18px;
}

.brand-mark {
  font-size: 30px;
  line-height: 1;
  filter: drop-shadow(0 4px 10px rgba(249, 115, 22, 0.35));
}

.brand-name {
  font-size: 1.02rem;
  font-weight: 700;
  letter-spacing: 0.02em;
}

.brand-sub {
  font-size: 0.72rem;
  color: var(--app-muted);
}

.drawer-footer {
  padding: 14px 20px 18px;
  border-top: 1px solid var(--app-divider);
}

.app-bar {
  border-bottom: 1px solid var(--app-divider);
  background: var(--app-appbar-bg) !important;
  backdrop-filter: blur(14px);
}

.theme-toggle {
  border-radius: 10px;
}

.app-main {
  background:
    radial-gradient(1100px 520px at 8% -12%, var(--app-glow-primary), transparent 62%),
    radial-gradient(900px 480px at 96% 4%, var(--app-glow-secondary), transparent 58%);
}
</style>