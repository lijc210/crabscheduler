import type { ServerNodeOverview } from '@/types'

import { globalApi } from './client'

export const serverApi = {
  /** The control-plane process itself (administrators only). */
  node: () => globalApi.get<ServerNodeOverview>('/server-node'),
}
