import { i18n } from '@/i18n'
import type { RouteLocationNormalized, RouteLocationNormalizedLoaded } from 'vue-router'

/**
 * Settings tabs. The value is the i18n key used both as the page heading and
 * as the app-bar title, so a tab switch renames the page instead of leaving a
 * generic "管理节点" above three quite different panels.
 */
export const settingsTabTitles = {
  users: '用户管理',
  workspaces: '工作空间',
  general: '参数配置',
  nodes: '服务端节点',
} as const

export type SettingsTab = keyof typeof settingsTabTitles

/** Translated heading for a settings tab; safe to call inside a computed. */
export function settingsTabTitle(tab: SettingsTab): string {
  return i18n.global.t(settingsTabTitles[tab])
}

/** Reads `?tab=`, accepting the old `logs` name of the server-node tab. */
export function settingsTabFromQuery(value: unknown): SettingsTab {
  const raw = typeof value === 'string' ? value : ''
  const key = raw === 'logs' ? 'nodes' : raw
  return key in settingsTabTitles ? (key as SettingsTab) : 'general'
}

/**
 * Title for the app bar and `document.title`, derived from the active
 * sub-view. Pages that only differ by route use their route meta; the settings
 * page keeps one route and encodes the tab in the query.
 */
export function resolvePageTitle(
  route: RouteLocationNormalized | RouteLocationNormalizedLoaded,
): string {
  if (route.name === 'settings') return settingsTabTitle(settingsTabFromQuery(route.query.tab))
  const title = route.meta.title
  return typeof title === 'string' ? i18n.global.t(title) : 'Crabscheduler'
}
