import type { ScriptChangeKind } from '@/types'

export const scriptChangeLabels: Record<ScriptChangeKind, string> = {
  added: '新增',
  modified: '修改',
  deleted: '删除',
}
