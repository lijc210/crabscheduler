import { createRouter, createWebHistory } from 'vue-router'

import { clearSession, consoleIdentity, initializeSession } from '@/api/auth'
import DefaultLayout from '@/layouts/DefaultLayout.vue'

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
          meta: { title: '执行记录' },
        },
        {
          path: 'workflow-runs',
          name: 'workflow-runs',
          component: () => import('@/views/WorkflowRunsView.vue'),
          meta: { title: '工作流记录' },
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
          meta: { title: '配置管理', global: true },
        },
        {
          path: 'users',
          name: 'users',
          component: () => import('@/views/UsersView.vue'),
          meta: { title: '用户管理', global: true, adminOnly: true },
        },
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
  const title = typeof to.meta.title === 'string' ? to.meta.title : ''
  document.title = title ? `${title} · Crabscheduler` : 'Crabscheduler'
})

export default router
