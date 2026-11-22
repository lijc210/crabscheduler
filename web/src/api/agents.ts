import type { Agent } from '@/types'

import { api } from './client'

export const agentsApi = {
  list: () => api.get<Agent[]>('/agents'),
  remove: (id: string) => api.delete(`/agents/${id}`),
}