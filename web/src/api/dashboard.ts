import type { DashboardSummary } from '@/types'

import { api } from './client'

export const dashboardApi = {
  summary: (rangeHours = 24) => api.get<DashboardSummary>(`/dashboard/summary?rangeHours=${rangeHours}`),
}
