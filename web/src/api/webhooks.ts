import type { Webhook, WebhookBodyFormat, WebhookOption } from '@/types'
import { api, globalApi } from './client'

export interface WebhookSettingsEntry extends Webhook {
  inUse: boolean
}

export type WebhookInput = Omit<Webhook, 'id' | 'headers'> & { id?: string; headers?: Record<string, string> }

export const webhooksApi = {
  options: () => api.get<WebhookOption[]>('/webhooks'),
  list: () => globalApi.get<WebhookSettingsEntry[]>('/settings/webhooks'),
  save: (hooks: WebhookInput[]) => globalApi.put<WebhookSettingsEntry[]>('/settings/webhooks', hooks),
  test: (url: string, headers: Record<string, string>, body: string | null, contentType: WebhookBodyFormat | null) =>
    globalApi.post<{ delivered: boolean }>('/settings/webhooks/test', { url, headers, body, contentType }),
}
