import type { JobRun, Page, RunStatus } from '@/types'

import { api } from './client'

export interface RunQuery {
  jobId?: string
  agentId?: string
  status?: RunStatus | ''
  queuedAfter?: string
  limit?: number
  offset?: number
}

export const runsApi = {
  list: (query: RunQuery = {}) => {
    const params = new URLSearchParams()
    if (query.jobId) params.set('jobId', query.jobId)
    if (query.agentId) params.set('agentId', query.agentId)
    if (query.status) params.set('status', query.status)
    if (query.queuedAfter) params.set('queuedAfter', query.queuedAfter)
    params.set('limit', String(query.limit ?? 25))
    params.set('offset', String(query.offset ?? 0))
    return api.get<Page<JobRun>>(`/runs?${params.toString()}`)
  },
  get: (id: string) => api.get<JobRun>(`/runs/${id}`),
}
