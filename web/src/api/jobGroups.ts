import type { JobGroupView } from '@/types'

import { api } from './client'

export const jobGroupsApi = {
  list: () => api.get<JobGroupView[]>('/job-groups'),
  create: (name: string) => api.post<JobGroupView>('/job-groups', { name }),
  update: (id: string, input: { name?: string; sortOrder?: number }) =>
    api.patch<JobGroupView>(`/job-groups/${id}`, input),
  remove: (id: string, ungroup = false) =>
    api.delete(`/job-groups/${id}${ungroup ? '?ungroup=true' : ''}`),
}
