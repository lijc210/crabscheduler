import type { Page, WebhookDelivery, WebhookDeliveryDetail, WebhookDeliveryOutcome } from '@/types'

import { api } from './client'

export interface WebhookDeliveryQuery {
  outcome?: WebhookDeliveryOutcome | ''
  webhookId?: string
  runId?: string
  jobId?: string
  limit?: number
  offset?: number
}

export const webhookDeliveriesApi = {
  list: (query: WebhookDeliveryQuery = {}) => {
    const params = new URLSearchParams()
    if (query.outcome) params.set('outcome', query.outcome)
    if (query.webhookId) params.set('webhookId', query.webhookId)
    if (query.runId) params.set('runId', query.runId)
    if (query.jobId) params.set('jobId', query.jobId)
    params.set('limit', String(query.limit ?? 25))
    params.set('offset', String(query.offset ?? 0))
    return api.get<Page<WebhookDelivery>>(`/webhook-deliveries?${params.toString()}`)
  },
  /** Full request parameters and the receiver's response for one attempt. */
  get: (id: number) => api.get<WebhookDeliveryDetail>(`/webhook-deliveries/${id}`),
}
