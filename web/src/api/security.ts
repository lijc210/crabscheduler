import type { ConsoleSecurity } from '@/types'

import { globalApi } from './client'

export const securityApi = {
  /** Public on purpose: the login page has to explain an unusable transport. */
  get: () => globalApi.get<ConsoleSecurity>('/security'),
}
