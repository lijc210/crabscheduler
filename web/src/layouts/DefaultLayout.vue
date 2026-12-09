<template>
  <v-navigation-drawer
    id="main-navigation"
    :model-value="!compactNav || navOpen"
    :permanent="!compactNav"
    :mobile="compactNav"
    :temporary="compactNav"
    :retain-focus="compactNav"
    :aria-label="$t('主导航')"
    width="248"
    class="app-drawer"
    @update:model-value="(value) => { if (compactNav) navOpen = value }"
    @keydown.esc="closeNavigation"
  >
    <div class="brand">
      <span class="brand-mark">🦀</span>
      <div>
        <div class="brand-name">Crabscheduler</div>
        <div class="brand-sub">{{ $t('分布式任务调度') }}</div>
      </div>
    </div>

    <v-divider class="mx-4" />

    <v-list nav density="comfortable" class="mt-2">
      <v-list-item
        v-for="item in navItems"
        :key="item.to"
        :to="item.to"
        :exact="item.to === '/'"
        :active="isNavActive(item.to)"
        :prepend-icon="item.icon"
        :title="item.title"
        color="primary"
        :disabled="noWorkspace && item.to !== '/settings'"
        @click="closeNavigation"
      />
    </v-list>

    <template #append>
      <div class="drawer-footer">
        <div class="d-flex align-center ga-2 mb-3">
          <v-icon icon="mdi-account-circle-outline" size="20" />
          <span class="text-truncate" :title="consoleIdentity?.username">{{ consoleIdentity?.username }}</span>
          <v-spacer />
          <v-chip v-if="consoleIdentity?.devMode" size="x-small" color="warning" variant="tonal">{{ $t('本地开发') }}</v-chip>
          <v-btn v-else icon="mdi-logout" variant="text" size="small" :aria-label="$t('退出登录')" :title="$t('退出登录')"
            :loading="loggingOut" @click="signOut" />
        </div>
        <div v-if="logoutError" role="alert" class="text-error text-caption mb-2">{{ logoutError }}</div>
        <div class="d-flex align-center ga-2 text-caption">
          <v-icon icon="mdi-package-variant-closed" size="14" />
          <span>v0.1.0</span>
        </div>
        <div class="text-caption text-medium-emphasis mt-1">Rust · Vue · Vuetify</div>
      </div>
    </template>
  </v-navigation-drawer>

  <v-app-bar flat density="comfortable" class="app-bar">
    <v-app-bar-nav-icon v-if="compactNav" id="navigation-toggle" icon="mdi-menu" :aria-label="$t('导航菜单')"
      :aria-expanded="navOpen" aria-controls="main-navigation" @click="toggleNavigation" />
    <v-app-bar-title class="text-subtitle-1 font-weight-medium">
      {{ currentTitle }}
    </v-app-bar-title>
    <v-spacer v-if="!compactNav" />
    <v-menu v-if="workspace && !route.meta.global">
      <template #activator="{ props }">
        <v-btn v-bind="props" variant="tonal" size="small" class="mr-3 workspace-switch"
          :prepend-icon="workspaceGit[workspace] === true ? 'mdi-source-repository' : 'mdi-folder-outline'"
          append-icon="mdi-chevron-down" :aria-label="`工作空间：${workspace}，${workspaceType(workspace)}`">
          <span class="text-truncate">{{ workspace }}</span>
          <span class="workspace-type text-caption">{{ workspaceType(workspace) }}</span>
        </v-btn>
      </template>
      <v-list density="compact" max-height="320">
        <v-list-item v-for="id in workspaceIds" :key="id" :title="id" :subtitle="workspaceType(id)" :active="id === workspace"
          @click="switchWorkspace(id)" />
      </v-list>
    </v-menu>

    <!-- Language switcher -->
    <v-menu location="bottom end">
      <template #activator="{ props }">
        <v-btn v-bind="props" variant="text" size="small" class="lang-switch" :aria-label="$t('切换语言')"
          :title="$t('切换语言')">
          <v-icon icon="mdi-translate" size="18" />
          <span class="lang-code ml-1">{{ locale === 'en' ? 'EN' : '中' }}</span>
        </v-btn>
      </template>
      <v-list density="compact" :aria-label="$t('语言')">
        <v-list-item v-for="option in localeOptions" :key="option.value"
          :title="option.label" :active="locale === option.value"
          @click="handleLocaleChange(option.value)" />
      </v-list>
    </v-menu>

    <!-- Theme switcher -->
    <v-menu location="bottom end">
      <template #activator="{ props }">
        <v-btn v-bind="props" variant="text" size="small"
          :icon="themeOptions.find(option => option.value === themeMode)?.icon"
          :aria-label="$t('切换主题')" :title="$t('切换主题')" />
      </template>
      <v-list density="compact" :aria-label="$t('主题')">
        <v-list-item v-for="option in themeOptions" :key="option.value"
          :prepend-icon="option.icon" :title="option.label" :active="themeMode === option.value"
          @click="setMode(option.value)" />
      </v-list>
    </v-menu>
  </v-app-bar>

  <v-main class="app-main">
    <v-container fluid class="app-content pa-3 pa-sm-4 pa-md-6">
      <SecurityAlerts />
      <router-view v-if="workspace || route.meta.global" />
      <v-alert v-else-if="workspaceError" type="error" variant="tonal">
        工作空间加载失败：{{ workspaceError }}
        <v-btn variant="text" @click="loadWorkspaces">{{ $t('重试') }}</v-btn>
      </v-alert>
      <v-progress-linear v-else-if="!workspacesLoaded" indeterminate color="primary" />
      <WorkspaceSetup v-else-if="noWorkspace" @created="loadWorkspaces" />
      <v-alert v-else type="info" variant="tonal">{{ $t('当前账号未获授权访问任何工作空间，请联系管理员。') }}</v-alert>
    </v-container>
  </v-main>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useDisplay } from 'vuetify'

import SecurityAlerts from '@/components/SecurityAlerts.vue'
import WorkspaceSetup from '@/components/WorkspaceSetup.vue'
import { useAppLocale } from '@/composables/useLocale'
import { useAppTheme } from '@/composables/useTheme'
import { initializeWorkspaces } from '@/api/client'
import { consoleIdentity, logout } from '@/api/auth'
import { localeOptions } from '@/i18n'
import type { AppLocale } from '@/locales'
import { resolvePageTitle } from '@/utils/pageTitle'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const { locale, setLocale } = useAppLocale()

function handleLocaleChange(value: AppLocale) {
  setLocale(value)
}
const route = useRoute()
const router = useRouter()
const loggingOut = ref(false)
const logoutError = ref('')

async function signOut() {
  loggingOut.value = true
  logoutError.value = ''
  try {
    await logout()
    await router.replace({ name: 'login' })
  } catch (err) {
    logoutError.value = err instanceof Error ? err.message : t('退出登录失败')
  } finally {
    loggingOut.value = false
  }
}
const { smAndDown: compactNav } = useDisplay()
const navOpen = ref(false)
watch([compactNav, () => route.fullPath], () => { navOpen.value = false })

async function toggleNavigation(event: MouseEvent) {
  navOpen.value = !navOpen.value
  if (!navOpen.value || event.detail !== 0) return
  await nextTick()
  const drawer = document.getElementById('main-navigation')
  const link = drawer?.querySelector<HTMLElement>('a[aria-current="page"]')
    ?? drawer?.querySelector<HTMLElement>('a')
  link?.focus({ preventScroll: true })
}

function closeNavigation() {
  if (!compactNav.value || !navOpen.value) return
  if (document.activeElement?.matches('#main-navigation :focus-visible')) {
    document.getElementById('navigation-toggle')?.focus({ preventScroll: true })
  }
  navOpen.value = false
}

const workspace = ref('')
const workspaceIds = ref<string[]>([])
const workspaceGit = ref<Record<string, boolean | null>>({})
const workspaceError = ref('')
const workspacesLoaded = ref(false)
/// 实例还没有任何空间（全新安装）：显示初始化引导，而不是「未授权」提示。
const noWorkspace = ref(false)

function workspaceType(id: string) {
  const isGit = workspaceGit.value[id]
  if (isGit === true) return t('Git 仓库')
  if (isGit === false) return t('普通目录')
  return t('类型未知')
}

async function loadWorkspaces() {
  workspaceError.value = ''
  try {
    const { catalog, activeId } = await initializeWorkspaces()
    workspaceIds.value = catalog.ids
    workspaceGit.value = catalog.gitRepositories ?? {}
    workspace.value = activeId ?? ''
    noWorkspace.value = catalog.ids.length === 0 && catalog.defaultId === null
    workspacesLoaded.value = true
  } catch (err) {
    workspaceError.value = err instanceof Error ? err.message : String(err)
  }
}

function switchWorkspace(id: string) {
  if (id === workspace.value) return
  // A fresh document pins every request (including in-flight edits) to its original workspace.
  const url = new URL(route.name === 'job-detail' ? '/jobs' : route.path, location.origin)
  url.searchParams.set('workspace', id)
  location.assign(url.href)
}

onMounted(loadWorkspaces)

// 「管理节点」里新建空间后重新解析当前空间：首个空间创建后无需刷新页面即可进入控制台。
function reloadOnWorkspaceChange() {
  void loadWorkspaces()
}
onMounted(() => window.addEventListener('cs-workspaces-changed', reloadOnWorkspaceChange))
onUnmounted(() => window.removeEventListener('cs-workspaces-changed', reloadOnWorkspaceChange))

const { mode: themeMode, options: themeOptions, setMode } = useAppTheme()

const currentTitle = computed(() => resolvePageTitle(route))

const navItems = computed(() => [
  { title: t('总览'), icon: 'mdi-view-dashboard-outline', to: '/' },
  { title: t('任务管理'), icon: 'mdi-calendar-clock-outline', to: '/jobs' },
  { title: t('脚本管理'), icon: 'mdi-file-code-outline', to: '/scripts' },
  { title: t('执行记录'), icon: 'mdi-history', to: '/runs' },
  { title: t('执行节点'), icon: 'mdi-server-network', to: '/agents' },
  { title: t('管理节点'), icon: 'mdi-cog-outline', to: '/settings' },
])

/// 常驻任务与定时任务共用 /jobs 入口，侧边栏保持同一项高亮；其余入口沿用默认匹配。
function isNavActive(to: string): boolean | undefined {
  if (to !== '/jobs') return undefined
  return route.path === '/jobs' || route.path.startsWith('/jobs/')
}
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

.workspace-switch {
  max-width: 230px;
  text-transform: none;
}

.workspace-switch :deep(.v-btn__content) {
  min-width: 0;
  gap: 8px;
}

.workspace-type {
  flex-shrink: 0;
}

@media (max-width: 959.98px) {
  .app-bar :deep(.v-toolbar-title) {
    min-width: 0;
    margin-inline-start: 0;
  }

  .workspace-switch {
    max-width: clamp(136px, 46vw, 210px);
    min-height: 48px;
    margin-inline-end: 4px !important;
  }

  .app-drawer :deep(.v-list-item) {
    min-height: 48px;
  }
}

@media (max-width: 599.98px) {
  .workspace-switch :deep(.v-btn__prepend) {
    display: none;
  }
}

.app-main {
  background:
    radial-gradient(1100px 520px at 8% -12%, var(--app-glow-primary), transparent 62%),
    radial-gradient(900px 480px at 96% 4%, var(--app-glow-secondary), transparent 58%);
}
</style>
