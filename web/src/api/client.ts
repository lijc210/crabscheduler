import type { WorkspaceCatalog } from '@/types'

const workspaceKey = 'cs-workspace'
let workspaceId: string | undefined

export async function initializeWorkspaces() {
  const catalog = await request<WorkspaceCatalog>('/workspaces', undefined, false)
  const preferred = new URL(location.href).searchParams.get('workspace') ?? sessionStorage.getItem(workspaceKey)
  workspaceId = preferred && catalog.ids.includes(preferred) ? preferred : catalog.defaultId ?? undefined
  if (workspaceId) sessionStorage.setItem(workspaceKey, workspaceId)
  else sessionStorage.removeItem(workspaceKey)
  return { catalog, activeId: workspaceId }
}

export class ApiError extends Error {
  readonly status: number

  constructor(message: string, status: number) {
    super(message)
    this.name = 'ApiError'
    this.status = status
  }
}

interface ErrorBody {
  error?: {
    code?: string
    message?: string
  }
}

async function request<T>(path: string, init?: RequestInit, scoped = true): Promise<T> {
  if (scoped && !workspaceId) throw new ApiError('未选择已授权的工作空间', 403)
  const prefix = scoped && workspaceId ? `/workspaces/${encodeURIComponent(workspaceId)}` : ''
  const response = await fetch(`/api/v1${prefix}${path}`, {
    ...init,
    cache: 'no-store',
    headers: {
      'Content-Type': 'application/json',
      ...(init?.headers as Record<string, string> | undefined),
    },
  })

  if (!response.ok) {
    if (response.status === 401 && !path.startsWith('/auth/')) {
      window.dispatchEvent(new Event('cs-session-expired'))
    }
    let message = `请求失败（HTTP ${response.status}）`
    try {
      const body = (await response.json()) as ErrorBody
      if (body.error?.message) {
        message = body.error.message
      }
    } catch {
      // Non-JSON error response, keep the generic message.
    }
    throw new ApiError(message, response.status)
  }

  if (response.status === 204) {
    return undefined as T
  }

  return (await response.json()) as T
}

export const api = {
  get: <T>(path: string) => request<T>(path),
  post: <T>(path: string, body?: unknown) =>
    request<T>(path, {
      method: 'POST',
      body: body === undefined ? undefined : JSON.stringify(body),
    }),
  patch: <T>(path: string, body: unknown) =>
    request<T>(path, { method: 'PATCH', body: JSON.stringify(body) }),
  put: <T>(path: string, body: unknown) =>
    request<T>(path, { method: 'PUT', body: JSON.stringify(body) }),
  delete: (path: string) => request<void>(path, { method: 'DELETE' }),
}

export const globalApi = {
  get: <T>(path: string) => request<T>(path, undefined, false),
  post: <T>(path: string, body?: unknown) =>
    request<T>(path, { method: 'POST', body: body === undefined ? undefined : JSON.stringify(body) }, false),
  patch: <T>(path: string, body: unknown) =>
    request<T>(path, { method: 'PATCH', body: JSON.stringify(body) }, false),
  delete: (path: string) => request<void>(path, { method: 'DELETE' }, false),
  put: <T>(path: string, body: unknown) =>
    request<T>(path, { method: 'PUT', body: JSON.stringify(body) }, false),
}
