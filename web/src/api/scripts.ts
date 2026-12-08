import type { GitVersion, Publication, ScriptChanges, ScriptCommitRequest, ScriptDetail, ScriptListResponse, ScriptReleaseOverview } from '@/types'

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
  rename: (from: string, to: string) => api.post<{ name: string }>('/script-renames', { from, to }),
  delete: (name: string) => api.delete(scriptUrl(name)),
  deleteDirectory: (name: string) => api.delete(`/script-directories/${name.split('/').map(encodeURIComponent).join('/')}`),
  history: (path?: string, before?: string) => {
    const query = new URLSearchParams()
    if (path) query.set('path', path)
    if (before) query.set('before', before)
    return api.get<ScriptReleaseOverview>(`/script-releases${query.size ? `?${query}` : ''}`)
  },
  publish: (commit: string) => api.post<Publication>('/script-releases', { commit }),
  changes: () => api.get<ScriptChanges>('/script-commits'),
  commit: (request: ScriptCommitRequest) => api.post<GitVersion>('/script-commits', request),
}
