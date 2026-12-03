import type { JobRun, Page, RunLogPage, RunStatus } from '@/types'

import { api } from './client'

export interface DeleteRunsResult {
  deleted: number
  /** Still queued or running, so they were left alone. */
  skippedActive: number
  /** Already gone when the request arrived. */
  missing: number
}

export interface RunQuery {
  jobId?: string
  agentId?: string
  status?: RunStatus | ''
  queuedAfter?: string
  /// true 只看常驻任务，false 只看定时任务，省略则不限。
  resident?: boolean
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
    if (query.resident !== undefined) params.set('resident', String(query.resident))
    params.set('limit', String(query.limit ?? 25))
    params.set('offset', String(query.offset ?? 0))
    return api.get<Page<JobRun>>(`/runs?${params.toString()}`)
  },
  get: (id: string) => api.get<JobRun>(`/runs/${id}`),
  remove: (id: string) => api.delete(`/runs/${encodeURIComponent(id)}`),
  /** Delete finished runs in bulk; active ones are skipped and reported. */
  removeMany: (ids: string[]) => api.post<DeleteRunsResult>('/runs/delete', { ids }),
  /** Live output of a running run; reading also opens the node's stream. */
  logs: (id: string, after: number, limit = 500) =>
    api.get<RunLogPage>(`/runs/${encodeURIComponent(id)}/logs?after=${after}&limit=${limit}`),
}
