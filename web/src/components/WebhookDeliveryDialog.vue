<template>
  <v-dialog v-model="open" max-width="880" :fullscreen="xs" scrollable aria-labelledby="delivery-detail-title">
    <v-card>
      <v-card-title class="d-flex align-center ga-2 pt-4 px-4 px-sm-6">
        <v-icon icon="mdi-send-check-outline" color="primary" class="d-none d-sm-inline-flex" />
        <span id="delivery-detail-title">{{ $t('回调详情') }}</span>
        <v-chip v-if="meta" :color="meta.color" size="small" variant="tonal" :prepend-icon="meta.icon">
          {{ meta.label }}
        </v-chip>
        <v-spacer />
        <v-btn icon="mdi-close" variant="text" size="small" :aria-label="$t('关闭回调详情')" @click="open = false" />
      </v-card-title>

      <v-card-text class="px-4 px-sm-6 break-anywhere">
        <v-progress-linear v-if="loading" indeterminate color="primary" class="mb-4" />
        <v-alert v-else-if="loadError" type="error" variant="tonal" density="compact" class="mb-4">
          {{ loadError }}
        </v-alert>

        <template v-if="detail">
          <v-row dense class="mb-2">
            <v-col cols="12" md="6">
              <div class="detail-label">{{ $t('回调') }}</div>
              <div class="detail-value">{{ detail.webhookName || '—' }}</div>
            </v-col>
            <v-col cols="12" md="6">
              <div class="detail-label">{{ $t('事件') }}</div>
              <div class="detail-value">{{ eventLabel(detail.event) }}</div>
            </v-col>
            <v-col cols="12" md="6">
              <div class="detail-label">{{ $t('发送时间') }}</div>
              <div class="detail-value">{{ formatDateTime(detail.createdAt) }}</div>
            </v-col>
            <v-col cols="6" md="3">
              <div class="detail-label">{{ $t('耗时') }}</div>
              <div class="detail-value">{{ formatDuration(detail.durationMs) }}</div>
            </v-col>
            <v-col cols="6" md="3">
              <div class="detail-label">{{ $t('尝试') }}</div>
              <div class="detail-value">{{ $t('第') }} {{ detail.attempts }} {{ $t('次') }}</div>
            </v-col>
            <v-col v-if="detail.runId" cols="12" md="6">
              <div class="detail-label">{{ $t('执行记录') }}</div>
              <div class="detail-value mono" :title="detail.runId">{{ detail.runId }}</div>
            </v-col>
          </v-row>

          <v-alert v-if="detail.error" type="error" variant="tonal" density="compact" class="mb-4">
            {{ detail.error }}
          </v-alert>

          <div class="section-title">{{ $t('请求') }}</div>
          <v-row dense class="mb-2">
            <v-col cols="12">
              <div class="detail-label">{{ $t('地址') }}</div>
              <div class="detail-value mono">POST {{ detail.url || '—' }}</div>
            </v-col>
            <v-col cols="12" md="6">
              <div class="detail-label">Content-Type</div>
              <div class="detail-value mono">{{ detail.contentType }}</div>
            </v-col>
            <v-col cols="12" md="6">
              <div class="detail-label">{{ $t('响应状态') }}</div>
              <div class="detail-value mono">{{ detail.statusCode ?? '—' }}</div>
            </v-col>
          </v-row>

          <div class="detail-label mb-1">{{ $t('请求头') }}</div>
          <pre class="code-block mb-4">{{ headersText }}</pre>

          <div class="detail-label mb-1">{{ $t('请求体（占位符已替换）') }}</div>
          <pre class="code-block mb-4">{{ detail.body || $t('（空）') }}</pre>

          <div class="section-title">{{ $t('响应') }}</div>
          <pre class="code-block mb-4">{{ detail.response || $t('（接收端没有返回内容）') }}</pre>

          <div class="section-title">{{ $t('事件参数') }}</div>
          <pre class="code-block">{{ payloadText }}</pre>
        </template>
      </v-card-text>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useDisplay } from 'vuetify'

import { webhookDeliveriesApi } from '@/api/webhookDeliveries'
import type { WebhookDeliveryDetail, WebhookDeliveryOutcome } from '@/types'
import { formatDateTime, formatDuration } from '@/utils/format'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const { xs } = useDisplay()

const props = defineProps<{
  modelValue: boolean
  id: number | null
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
}>()

const detail = ref<WebhookDeliveryDetail | null>(null)
const loading = ref(false)
const loadError = ref('')

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

const outcomeMeta: Record<WebhookDeliveryOutcome, { label: string; color: string; icon: string }> = {
  succeeded: { label: t('投递成功'), color: 'success', icon: 'mdi-check-circle-outline' },
  failed: { label: t('失败，等待重试'), color: 'warning', icon: 'mdi-alert-outline' },
  exhausted: { label: t('重试用尽，已放弃'), color: 'error', icon: 'mdi-close-circle-outline' },
  skipped: { label: t('未发送（回调已删除）'), color: 'default', icon: 'mdi-cancel' },
}

const meta = computed(() => (detail.value ? outcomeMeta[detail.value.outcome] : null))

const eventLabels: Record<string, string> = {
  started: t('开始执行'),
  succeeded: t('执行成功'),
  failed: t('执行失败'),
  test: t('测试发送'),
}

function eventLabel(event: string) {
  return eventLabels[event] ?? event
}

const headersText = computed(() => {
  const headers = detail.value?.headers ?? {}
  if (!Object.keys(headers).length) return t('（无自定义请求头）')
  return Object.entries(headers)
    .map(([name, value]) => `${name}: ${value}`)
    .join('\n')
})

const payloadText = computed(() => {
  if (!detail.value) return ''
  return JSON.stringify(detail.value.payload, null, 2)
})

watch([open, () => props.id], async ([visible, id], _previous, onCleanup) => {
  detail.value = null
  loadError.value = ''
  loading.value = Boolean(visible && id)
  if (!visible || id === null) return
  let active = true
  onCleanup(() => { active = false })
  try {
    const result = await webhookDeliveriesApi.get(id)
    if (active) detail.value = result
  } catch (err) {
    if (active) loadError.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (active) loading.value = false
  }
}, { immediate: true })
</script>

<style scoped>
.section-title {
  font-size: 0.85rem;
  font-weight: 600;
  margin: 4px 0 8px;
}

.detail-label {
  font-size: 0.72rem;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--app-faint);
  margin-bottom: 2px;
}

.detail-value {
  font-size: 0.85rem;
  margin-bottom: 10px;
  word-break: break-word;
}

.code-block {
  background: rgba(var(--v-theme-on-surface), 0.05);
  border-radius: 8px;
  padding: 12px;
  font-size: 0.78rem;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 320px;
  overflow: auto;
}
</style>
