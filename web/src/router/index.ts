import { createRouter, createWebHistory } from 'vue-router'

import { clearSession, consoleIdentity, initializeSession } from '@/api/auth'
import DefaultLayout from '@/layouts/DefaultLayout.vue'
import { resolvePageTitle } from '@/utils/pageTitle'

const router = createRouter({
  history: createWebHistory(),
  scrollBehavior: (_to, _from, savedPosition) => savedPosition ?? { top: 0 },
  routes: [
    {
      path: '/login',
      name: 'login',
      component: () => import('@/views/LoginView.vue'),
      meta: { title: '登录' },
    },
    {
      path: '/',
      component: DefaultLayout,
      children: [
        {
          path: '',
          name: 'dashboard',
          component: () => import('@/views/DashboardView.vue'),
          meta: { title: '总览' },
        },
        {
          path: 'jobs',
          name: 'jobs',
          component: () => import('@/views/JobsView.vue'),
          meta: { title: '定时任务' },
        },
        {
          path: 'daemons',
          name: 'daemons',
          component: () => import('@/views/JobsView.vue'),
          meta: { title: '常驻任务' },
        },
        {
          path: 'jobs/:id',
          name: 'job-detail',
          component: () => import('@/views/JobDetailView.vue'),
          meta: { title: '任务详情' },
        },
        {
          path: 'workflows',
          name: 'workflows',
          component: () => import('@/views/WorkflowsView.vue'),
          meta: { title: '工作流任务' },
        },
        {
          path: 'scripts',
          name: 'scripts',
          component: () => import('@/views/ScriptsView.vue'),
          meta: { title: '脚本管理' },
        },
        {
          path: 'runs',
          name: 'runs',
          component: () => import('@/views/RunsView.vue'),
          // The page is one of three record tabs; name it after the tab, like
          // `/jobs` and `/daemons` do.
          meta: { title: '定时任务记录' },
        },
        {
          path: 'daemon-runs',
          name: 'daemon-runs',
          component: () => import('@/views/RunsView.vue'),
          meta: { title: '常驻任务记录' },
        },
        {
          path: 'workflow-runs',
          name: 'workflow-runs',
          component: () => import('@/views/WorkflowRunsView.vue'),
          meta: { title: '工作流任务记录' },
        },
        {
          path: 'webhook-runs',
          name: 'webhook-runs',
          component: () => import('@/views/WebhookDeliveriesView.vue'),
          // 记录里带请求头与请求体，管理员之外不显示也不允许进入。
          meta: { title: '回调记录', adminOnly: true },
        },
        {
          path: 'agents',
          name: 'agents',
          component: () => import('@/views/AgentsView.vue'),
          meta: { title: '执行节点' },
        },
        {
          path: 'settings',
          name: 'settings',
          component: () => import('@/views/SettingsView.vue'),
          meta: { title: '管理节点', global: true },
        },
        // User management now lives in a tab of the settings page.
        { path: 'users', redirect: { name: 'settings', query: { tab: 'users' } } },
      ],
    },
    { path: '/:pathMatch(.*)*', redirect: '/' },
  ],
})

router.beforeEach(async (to) => {
  try {
    await initializeSession()
  } catch {
    // Keep the login form accessible when the server is temporarily unavailable.
  }
  if (to.name === 'login') return consoleIdentity.value ? { name: 'dashboard' } : true
  if (!consoleIdentity.value) return { name: 'login', query: { next: to.fullPath } }
  if (to.meta.adminOnly && !consoleIdentity.value.isAdmin) return { name: 'dashboard' }
})

window.addEventListener('cs-session-expired', () => {
  clearSession()
  const current = router.currentRoute.value
  if (current.name !== 'login') {
    void router.replace({ name: 'login', query: { next: current.fullPath } })
  }
})

router.afterEach((to) => {
  // Sub-tabs rename the page, so the document follows the resolved title.
  document.title = `${resolvePageTitle(to)} · Crabscheduler`
})

export default router
