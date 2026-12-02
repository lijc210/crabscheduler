import { onUnmounted, ref, type Ref } from 'vue'

/** Any log line that can be fed to a viewer. */
export interface LogEntryLike {
  seq: number
}

export interface LogFeedPage<T> {
  entries: T[]
  /** Highest sequence the server holds; a smaller value means it restarted. */
  latestSeq: number
  /** Oldest retained sequence, used to detect lines that were overwritten. */
  oldestSeq: number
  receivedAt?: string | null
}

export interface LogFeedOptions {
  /** Lines requested per pull. */
  limit?: number
  /** Lines kept in the browser; older ones leave the view. */
  maxLines?: number
  /** Poll interval while running. */
  intervalMs?: number
}

/**
 * Incremental reader for a server-side log buffer.
 *
 * Shared by the node log dialog and the server log tab so cursor handling,
 * dropped-line detection and restart recovery behave identically in both.
 */
export function useLogFeed<T extends LogEntryLike>(
  fetcher: (after: number, limit: number) => Promise<LogFeedPage<T>>,
  options: LogFeedOptions = {},
) {
  const limit = options.limit ?? 500
  const maxLines = options.maxLines ?? 2_000
  const intervalMs = options.intervalMs ?? 2_000

  const entries = ref([]) as Ref<T[]>
  const lastSeq = ref(0)
  const dropped = ref(0)
  const loading = ref(false)
  const error = ref('')
  const receivedAt = ref<string | null>(null)
  const paused = ref(false)
  const running = ref(false)

  let timer: number | undefined
  let pulling = false
  let active = false
  let restart = false

  async function pull(reset: boolean) {
    if (!active || pulling) return
    pulling = true
    try {
      const page = await fetcher(reset ? 0 : lastSeq.value, limit)
      if (!active) return
      receivedAt.value = page.receivedAt ?? null
      if (reset) {
        entries.value = page.entries.slice(-maxLines)
        dropped.value = Math.max(0, page.oldestSeq - 1)
        lastSeq.value = page.entries.at(-1)?.seq ?? page.latestSeq
      } else if (page.latestSeq < lastSeq.value) {
        // The other side restarted and its buffer began again.
        restart = true
      } else {
        if (page.oldestSeq > lastSeq.value + 1) dropped.value += page.oldestSeq - lastSeq.value - 1
        if (page.entries.length) {
          entries.value = [...entries.value, ...page.entries].slice(-maxLines)
          lastSeq.value = page.entries[page.entries.length - 1].seq
        }
      }
      error.value = ''
    } catch (err) {
      if (active) error.value = err instanceof Error ? err.message : String(err)
    } finally {
      pulling = false
      loading.value = false
      if (restart) {
        restart = false
        entries.value = []
        lastSeq.value = 0
        dropped.value = 0
        void pull(true)
      }
    }
  }

  function start() {
    stop()
    active = true
    running.value = true
    entries.value = []
    lastSeq.value = 0
    dropped.value = 0
    error.value = ''
    receivedAt.value = null
    paused.value = false
    loading.value = true
    void pull(true)
    timer = window.setInterval(() => {
      if (!paused.value && !document.hidden) void pull(false)
    }, intervalMs)
  }

  function stop() {
    active = false
    running.value = false
    if (timer !== undefined) {
      window.clearInterval(timer)
      timer = undefined
    }
  }

  function clear() {
    entries.value = []
  }

  onUnmounted(stop)

  return {
    entries,
    lastSeq,
    dropped,
    loading,
    error,
    receivedAt,
    paused,
    running,
    start,
    stop,
    clear,
  }
}
