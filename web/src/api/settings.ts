import type { AgentHeartbeatPolicy, LogCapturePolicy, RetentionPolicy, RuntimeSettings, ScriptFilters, WebhookDefaults } from '@/types'

import { globalApi } from './client'

const path = '/settings/agent-heartbeat'

export const settingsApi = {
  get: () => globalApi.get<RuntimeSettings>(path),
  save: (policy: AgentHeartbeatPolicy) => globalApi.put<RuntimeSettings>(path, policy),
  saveLogCapture: (policy: LogCapturePolicy) => globalApi.put<RuntimeSettings>('/settings/log-capture', policy),
  saveRetention: (policy: RetentionPolicy) => globalApi.put<RuntimeSettings>('/settings/retention', policy),
  saveFailureGuard: (autoDisableAfterFailures: number) =>
    globalApi.put<RuntimeSettings>('/settings/failure-guard', { autoDisableAfterFailures }),
  getScriptFilters: () => globalApi.get<ScriptFilters>('/settings/script-filters'),
  saveScriptFilters: (hidePatterns: string[]) =>
    globalApi.put<ScriptFilters>('/settings/script-filters', { hidePatterns }),
  getWebhookDefaults: () => globalApi.get<WebhookDefaults>('/webhooks/defaults'),
  saveWebhookDefaults: (defaults: WebhookDefaults) =>
    globalApi.put<WebhookDefaults>('/settings/webhook-defaults', defaults),
}
