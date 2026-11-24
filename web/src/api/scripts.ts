import type { ScriptDetail, ScriptListResponse } from '@/types'

import { api } from './client'

function scriptUrl(name: string): string {
  return `/scripts/${name.split('/').map(encodeURIComponent).join('/')}`
}

export const scriptsApi = {
  list: () => api.get<ScriptListResponse>('/scripts'),
  get: (name: string) => api.get<ScriptDetail>(scriptUrl(name)),
  save: (name: string, content: string) => api.put<ScriptDetail>(scriptUrl(name), { content }),
  create: (name: string) => api.post<ScriptDetail>('/scripts', { name }),
  createDirectory: (name: string) => api.post<{ name: string }>('/script-directories', { name }),
}
