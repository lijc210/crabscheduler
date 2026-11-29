import { computed, shallowRef } from 'vue'

import { ApiError, globalApi } from '@/api/client'
import type { AgentAccessOptions, ConsoleIdentity, ConsoleUser } from '@/types'

const identity = shallowRef<ConsoleIdentity | null>(null)
let initialized = false
let pending: Promise<void> | undefined

export const consoleIdentity = computed(() => identity.value)
export const isAdmin = computed(() => identity.value?.isAdmin === true)
export const canWriteWorkspace = computed(() => identity.value?.canWrite === true)

export async function initializeSession() {
  if (initialized) return
  pending ??= globalApi.get<ConsoleIdentity>('/auth/me').then(value => {
    identity.value = value
    initialized = true
  }).catch(error => {
    if (!(error instanceof ApiError) || error.status !== 401) throw error
    clearSession()
  }).finally(() => { pending = undefined })
  await pending
}

export function clearSession() {
  identity.value = null
  initialized = true
}

export async function login(username: string, password: string) {
  identity.value = await globalApi.post<ConsoleIdentity>('/auth/login', { username, password })
  initialized = true
}

export async function logout() {
  await globalApi.post<void>('/auth/logout')
  clearSession()
}

type Grants = Pick<ConsoleUser, 'canWrite' | 'workspaceIds' | 'agentIds' | 'agentLabels'>

export const usersApi = {
  list: () => globalApi.get<ConsoleUser[]>('/users'),
  agentOptions: () => globalApi.get<AgentAccessOptions>('/user-agent-options'),
  create: (username: string, password: string, grants: Grants) =>
    globalApi.post<ConsoleUser>('/users', { username, password, ...grants }),
  update: (username: string, changes: Partial<Grants & { password: string; enabled: boolean }>) =>
    globalApi.patch<ConsoleUser>(`/users/${encodeURIComponent(username)}`, changes),
  remove: (username: string) => globalApi.delete(`/users/${encodeURIComponent(username)}`),
}
