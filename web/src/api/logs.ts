import type { ServerLogPage } from '@/types'

import { globalApi } from './client'

export const logsApi = {
  /** Buffered runtime log of the control-plane process (administrators only). */
  server: (after: number, limit: number) =>
    globalApi.get<ServerLogPage>(`/logs?after=${after}&limit=${limit}`),
}
