import type { CreateWorkspaceRequest, WorkspaceInfo } from '@/types'

import { globalApi } from './client'

export const workspacesApi = {
  list: () => globalApi.get<WorkspaceInfo[]>('/admin/workspaces'),
  create: (request: CreateWorkspaceRequest) =>
    globalApi.post<WorkspaceInfo>('/admin/workspaces', request),
}
