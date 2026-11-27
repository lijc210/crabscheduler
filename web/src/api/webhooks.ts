import type { Webhook, WebhookOption } from '@/types'
import { api, globalApi } from './client'

export type WebhookInput = Omit<Webhook, 'id' | 'headers'> & { id?: string; headers?: Record<string, string> }

export const webhooksApi = {
  options: () => api.get<WebhookOption[]>('/webhooks'),
  list: () => globalApi.get<Webhook[]>('/settings/webhooks'),
  save: (hooks: WebhookInput[]) => globalApi.put<Webhook[]>('/settings/webhooks', hooks),
}
