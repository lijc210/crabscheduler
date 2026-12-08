import { globalApi } from './client'

export type BackupKind = 'tasks' | 'workflows' | 'settings' | 'users'
export type RestoreMode = 'merge' | 'overwrite'
/** Which half of the `tasks` category to restore; empty means both. */
export type TaskKind = 'scheduled' | 'resident'

export interface BackupPolicy {
  enabled: boolean
  intervalHours: number
  keepCount: number
  lastBackupAt: string | null
}

export interface BackupEntry {
  id: string
  kind: BackupKind
  createdAt: string
  sizeBytes: number
  fileName: string
}

export interface BackupFile {
  fileName: string
  content: string
}

export interface RestoreResult {
  imported: number
  skipped: number
  workspaces: string[]
  warnings: string[]
}

export const backupsApi = {
  policy: () => globalApi.get<BackupPolicy>('/backups/policy'),
  savePolicy: (policy: Pick<BackupPolicy, 'enabled' | 'intervalHours' | 'keepCount'>) =>
    globalApi.put<BackupPolicy>('/backups/policy', policy),
  bundle: () => globalApi.post<BackupFile>('/backups/bundle'),
  list: (kind: BackupKind) => globalApi.get<BackupEntry[]>(`/backups/${kind}`),
  create: (kind: BackupKind) => globalApi.post<BackupEntry>(`/backups/${kind}`),
  read: (kind: BackupKind, id: string) => globalApi.get<BackupFile>(`/backups/${kind}/${id}`),
  restore: (
    kind: BackupKind,
    document: unknown,
    workspaceIds: string[],
    mode: RestoreMode,
    taskKinds: TaskKind[] = [],
  ) =>
    globalApi.post<RestoreResult>(`/backups/${kind}/restore`, { document, workspaceIds, mode, taskKinds }),
}
