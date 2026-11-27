import type { ExecutionRuntime, ExecutionRuntimeOption } from '@/types'
import { api, globalApi } from './client'

export const executionRuntimesApi = {
  options: () => api.get<ExecutionRuntimeOption[]>('/execution-runtimes'),
  list: () => globalApi.get<ExecutionRuntime[]>('/settings/execution-runtimes'),
  save: (runtimes: ExecutionRuntime[]) => globalApi.put<ExecutionRuntime[]>('/settings/execution-runtimes', runtimes),
}
