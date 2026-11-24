import type { JobView, RunStatus, ScheduleKind, TriggerKind } from '@/types'

export function formatDateTime(value?: string | null): string {
  if (!value) return '—'
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return '—'
  return new Intl.DateTimeFormat('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  }).format(date)
}

export function formatRelative(value?: string | null): string {
  if (!value) return '—'
  const timestamp = new Date(value).getTime()
  if (Number.isNaN(timestamp)) return '—'

  const diff = Date.now() - timestamp
  const absolute = Math.abs(diff)
  if (absolute < 45_000) return diff >= 0 ? '刚刚' : '即将'

  const suffix = diff >= 0 ? '前' : '后'
  const units: Array<[number, string]> = [
    [86_400_000, '天'],
    [3_600_000, '小时'],
    [60_000, '分钟'],
  ]
  for (const [millis, label] of units) {
    if (absolute >= millis) {
      return `${Math.floor(absolute / millis)} ${label}${suffix}`
    }
  }
  return `${Math.floor(absolute / 1000)} 秒${suffix}`
}

export function formatDuration(millis?: number | null): string {
  if (millis === null || millis === undefined) return '—'
  if (millis < 1000) return `${millis} ms`
  if (millis < 60_000) return `${(millis / 1000).toFixed(2)} s`
  const minutes = Math.floor(millis / 60_000)
  const seconds = Math.round((millis % 60_000) / 1000)
  return `${minutes}m ${seconds}s`
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—'
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
}

/**
 * Short label for a job command. Script jobs store an absolute path, so show
 * just the file name in dense tables; free-form commands are returned as-is.
 */
export function scriptLabel(command: string): string {
  const trimmed = command.trim()
  if (!trimmed || /\s/.test(trimmed)) return trimmed
  const index = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
  return index >= 0 ? trimmed.slice(index + 1) : trimmed
}

export function scheduleLabel(kind: ScheduleKind): string {
  switch (kind) {
    case 'cron':
      return 'Cron'
    case 'interval':
      return '固定间隔'
    case 'manual':
      return '仅手动'
  }
}

export function scheduleText(job: Pick<JobView, 'scheduleKind' | 'scheduleExpr'>): string {
  switch (job.scheduleKind) {
    case 'cron':
      return job.scheduleExpr ? `Cron · ${job.scheduleExpr}` : 'Cron'
    case 'interval':
      return job.scheduleExpr ? `每 ${job.scheduleExpr}` : '固定间隔'
    case 'manual':
      return '仅手动触发'
  }
}

export function triggerLabel(trigger: TriggerKind): string {
  return trigger === 'schedule' ? '定时' : '手动'
}

export interface StatusMeta {
  label: string
  color: string
  icon: string
}

export function statusMeta(status: RunStatus): StatusMeta {
  switch (status) {
    case 'queued':
      return { label: '排队中', color: 'secondary', icon: 'mdi-timer-sand' }
    case 'running':
      return { label: '运行中', color: 'info', icon: 'mdi-progress-clock' }
    case 'succeeded':
      return { label: '成功', color: 'success', icon: 'mdi-check-circle' }
    case 'failed':
      return { label: '失败', color: 'error', icon: 'mdi-close-circle' }
    case 'timeout':
      return { label: '超时', color: 'warning', icon: 'mdi-timer-off' }
    case 'canceled':
      return { label: '已取消', color: 'grey', icon: 'mdi-cancel' }
  }
}

export function parseLabels(raw: string): Record<string, string> {
  const labels: Record<string, string> = {}
  for (const pair of raw.split(',')) {
    const trimmed = pair.trim()
    if (!trimmed) continue
    const index = trimmed.indexOf('=')
    if (index <= 0) {
      throw new Error(`标签格式错误：${trimmed}（应为 key=value）`)
    }
    const key = trimmed.slice(0, index).trim()
    const value = trimmed.slice(index + 1).trim()
    if (!key) {
      throw new Error(`标签格式错误：${trimmed}（key 不能为空）`)
    }
    labels[key] = value
  }
  return labels
}

export function formatLabels(labels: Record<string, string>): string {
  return Object.entries(labels)
    .map(([key, value]) => `${key}=${value}`)
    .join(', ')
}