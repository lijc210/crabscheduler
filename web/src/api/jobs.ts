import type {
  CreateJobInput,
  JobRun,
  JobSchedulePreview,
  JobView,
  Page,
  TriggerJobResponse,
  UpdateJobInput,
} from '@/types'

import { api } from './client'

export const jobsApi = {
  list: (agentId?: string) => api.get<JobView[]>(agentId ? `/jobs?${new URLSearchParams({ agentId })}` : '/jobs'),
  get: (id: string) => api.get<JobView>(`/jobs/${id}`),
  create: (input: CreateJobInput) => api.post<JobView>('/jobs', input),
  update: (id: string, input: UpdateJobInput) => api.patch<JobView>(`/jobs/${id}`, input),
  remove: (id: string, purge = false) => api.delete(`/jobs/${id}${purge ? '?purge=true' : ''}`),
  trigger: (id: string) => api.post<TriggerJobResponse>(`/jobs/${id}/trigger`),
  /** 克隆任务；省略 name 时服务端默认取名「原名 副本」，新任务默认停用。 */
  clone: (id: string, name?: string) => {
    const trimmed = name?.trim()
    return api.post<JobView>(`/jobs/${id}/clone`, trimmed ? { name: trimmed } : {})
  },
  schedulePreview: (id: string) => api.get<JobSchedulePreview>(`/jobs/${id}/schedule-preview`),
  runs: (id: string, limit = 50, offset = 0) =>
    api.get<Page<JobRun>>(`/jobs/${id}/runs?limit=${limit}&offset=${offset}`),
}
