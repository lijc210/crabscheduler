import type { AgentHeartbeatPolicy, LogCapturePolicy, RetentionPolicy, RuntimeSettings } from '@/types'

import { globalApi } from './client'

const path = '/settings/agent-heartbeat'

export const settingsApi = {
  get: () => globalApi.get<RuntimeSettings>(path),
  save: (policy: AgentHeartbeatPolicy) => globalApi.put<RuntimeSettings>(path, policy),
  saveLogCapture: (policy: LogCapturePolicy) => globalApi.put<RuntimeSettings>('/settings/log-capture', policy),
  saveRetention: (policy: RetentionPolicy) => globalApi.put<RuntimeSettings>('/settings/retention', policy),
}
