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
      class="mr-3"
    >
      /api/v1
    </v-chip>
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

const route = useRoute()

const currentTitle = computed(() =>
  typeof route.meta.title === 'string' ? route.meta.title : 'Crabscheduler',
)

const navItems = [
  { title: '总览', icon: 'mdi-view-dashboard-outline', to: '/' },
  { title: '任务管理', icon: 'mdi-calendar-clock-outline', to: '/jobs' },
  { title: '执行记录', icon: 'mdi-history', to: '/runs' },
  { title: '执行节点', icon: 'mdi-server-network', to: '/agents' },
]
</script>

<style scoped>
.app-drawer {
  border-right: 1px solid rgba(255, 255, 255, 0.06);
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
  color: rgba(255, 255, 255, 0.45);
}

.drawer-footer {
  padding: 14px 20px 18px;
  border-top: 1px solid rgba(255, 255, 255, 0.06);
}

.app-bar {
  border-bottom: 1px solid rgba(255, 255, 255, 0.06);
  background: rgba(11, 13, 18, 0.82) !important;
  backdrop-filter: blur(14px);
}

.app-main {
  background:
    radial-gradient(1100px 520px at 8% -12%, rgba(249, 115, 22, 0.12), transparent 62%),
    radial-gradient(900px 480px at 96% 4%, rgba(56, 189, 248, 0.09), transparent 58%);
}
</style>