import type { JobSchedulePreview, Page, SaveWorkflowInput, WorkflowRun, WorkflowView } from '@/types'

import { api } from './client'

export const workflowsApi = {
  list: () => api.get<WorkflowView[]>('/workflows'),
  get: (id: string) => api.get<WorkflowView>(`/workflows/${id}`),
  create: (input: SaveWorkflowInput) => api.post<WorkflowView>('/workflows', input),
  update: (id: string, input: SaveWorkflowInput) => api.put<WorkflowView>(`/workflows/${id}`, input),
  setEnabled: (id: string, enabled: boolean) => api.patch<void>(`/workflows/${id}/enabled`, { enabled }),
  schedulePreview: (id: string) => api.get<JobSchedulePreview>(`/workflows/${id}/schedule-preview`),
  remove: (id: string) => api.delete(`/workflows/${id}`),
  trigger: (id: string) => api.post<{ workflowRunId: string }>(`/workflows/${id}/trigger`),
  runs: (query: { workflowId?: string; status?: string; limit?: number; offset?: number } = {}) => {
    const params = new URLSearchParams()
    if (query.workflowId) params.set('workflowId', query.workflowId)
    if (query.status) params.set('status', query.status)
    params.set('limit', String(query.limit ?? 25))
    params.set('offset', String(query.offset ?? 0))
    return api.get<Page<WorkflowRun>>(`/workflow-runs?${params.toString()}`)
  },
  getRun: (id: string) => api.get<WorkflowRun>(`/workflow-runs/${id}`),
  removeRun: (id: string) => api.delete(`/workflow-runs/${encodeURIComponent(id)}`),
}
