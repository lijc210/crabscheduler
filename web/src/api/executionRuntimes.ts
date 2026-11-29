import type { ExecutionRuntime, ExecutionRuntimeOption } from '@/types'
import { api, globalApi } from './client'

export interface RuntimeSettingsEntry extends ExecutionRuntime {
  inUse: boolean
}

export const executionRuntimesApi = {
  options: () => api.get<ExecutionRuntimeOption[]>('/execution-runtimes'),
  list: () => globalApi.get<RuntimeSettingsEntry[]>('/settings/execution-runtimes'),
  save: (runtimes: ExecutionRuntime[]) => globalApi.put<RuntimeSettingsEntry[]>('/settings/execution-runtimes', runtimes),
}
