import type { AgentHeartbeatPolicy, AgentOverview } from '@/types'

import { api } from './client'

export const agentsApi = {
  list: () => api.get<AgentOverview[]>('/agents'),
  heartbeatPolicy: () => api.get<AgentHeartbeatPolicy>('/agents/heartbeat-policy'),
  setAcceptsTasks: (id: string, acceptsTasks: boolean) =>
    api.patch<void>(`/agents/${id}`, { acceptsTasks }),
  setCapacity: (id: string, capacity: number | null) =>
    api.put<void>(`/agents/${id}/capacity`, capacity),
  retire: (id: string) => api.delete(`/agents/${id}`),
}
