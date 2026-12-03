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
  runs: (limit = 25, offset = 0) =>
    api.get<Page<WorkflowRun>>(`/workflow-runs?limit=${limit}&offset=${offset}`),
  getRun: (id: string) => api.get<WorkflowRun>(`/workflow-runs/${id}`),
  removeRun: (id: string) => api.delete(`/workflow-runs/${encodeURIComponent(id)}`),
}
