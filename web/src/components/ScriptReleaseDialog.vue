<template>
  <v-dialog :model-value="true" max-width="760" :fullscreen="xs" :persistent="publishing" scrollable
    aria-labelledby="script-release-title" @update:model-value="close">
    <v-card>
      <v-card-title id="script-release-title">{{ path || !canWriteWorkspace ? '脚本版本' : '脚本版本与发布' }}</v-card-title>
      <v-card-text class="break-anywhere">
        <p class="mb-3 text-body-2">
          {{ source === 'snapshot'
            ? '发布所选快照中的整套脚本和依赖。可重新发布旧快照，不会读取或修改当前目录。'
            : '发布的是所选提交中的整套脚本和依赖，不包含工作区未提交的改动。可以重新发布旧版本，不会修改 Git 仓库。' }}
        </p>
        <v-btn variant="tonal" :loading="loading" :disabled="publishing" @click="load()">刷新版本</v-btn>
        <v-alert v-if="error" type="error" variant="tonal" class="mt-3" role="alert">{{ error }}</v-alert>
        <v-alert v-if="message" type="success" variant="tonal" class="mt-3" role="status">{{ message }}</v-alert>
        <div v-if="source === 'snapshot'" class="d-flex flex-wrap align-center ga-2 mt-3 history-filter">
          <v-text-field v-model="draftPath" label="查看脚本路径历史（含已删除文件）" placeholder="例如 deploy/release.sh"
            density="compact" hide-details :disabled="loading || publishing" @keydown.enter.prevent="filterHistory" />
          <v-btn :disabled="loading || publishing" variant="tonal" @click="filterHistory">查询历史</v-btn>
          <v-btn v-if="historyPath" :disabled="loading || publishing" variant="text" @click="resetFilter">查看全部</v-btn>
        </div>
        <template v-if="overview">
          <p class="mt-3 text-body-2">
            {{ source === 'snapshot' ? '普通目录快照' : `分支：${overview.branch || '无分支'}` }} · 当前发布：
            <code :title="current">{{ current ? current.slice(0, 12) : '尚未发布' }}</code>
          </p>
          <v-checkbox v-if="source === 'git' && path" v-model="onlyFile" :label="`只看 ${path} 的提交`" hide-details
            :disabled="loading || publishing" @update:model-value="load()" />
          <v-select v-model="selected" :items="options" :label="source === 'snapshot' ? '选择快照' : '选择提交'" class="mt-2"
            :disabled="loading || publishing" :no-data-text="'暂无版本'" @update:model-value="confirm = false" />
          <v-btn v-if="overview.nextVersion" variant="text" :disabled="loading || publishing" @click="load(overview.nextVersion)">加载更早的快照</v-btn>
          <p v-if="selectedVersion" class="text-body-2 mb-3">
            {{ selectedVersion.author ? `${selectedVersion.author} · ` : '' }}{{ formatDateTime(selectedVersion.committedAt) }}
            <br /><code class="version-hash">{{ selectedVersion.id }}</code>
          </p>
          <v-alert v-if="confirm" type="warning" variant="tonal" class="mb-3">
            确认发布：{{ current ? current.slice(0, 12) : '未发布' }} → {{ selected?.slice(0, 12) }}。
            已排队或正在运行的任务不受影响。
          </v-alert>
          <details v-if="overview.publications.length">
            <summary>发布历史（{{ overview.publications.length }}）</summary>
            <ul class="ms-5 mt-1 text-body-2 publication-history">
              <li v-for="(item, index) in overview.publications" :key="index">
                <code v-if="item.commit === current" :title="item.commit">{{ item.commit.slice(0, 12) }}</code>
                <button v-else type="button" class="text-primary" :disabled="loading || publishing" @click="selectPublication(item.commit)">
                  <code :title="item.commit">{{ item.commit.slice(0, 12) }}</code>
                </button>
                · {{ formatDateTime(item.publishedAt) }}{{ index === 0 ? ' · 当前' : '' }}
              </li>
            </ul>
          </details>
        </template>
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" :disabled="publishing" @click="close(false)">关闭</v-btn>
        <v-btn v-if="overview && canWriteWorkspace" color="primary" variant="flat" :loading="publishing" :disabled="!canPublish"
          @click="confirm ? publish() : confirm = true">{{ confirm ? '确认发布' : '发布' }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useDisplay } from 'vuetify'
import { scriptsApi } from '@/api'
import { canWriteWorkspace } from '@/api/auth'
import type { ScriptReleaseOverview, ScriptVersionSource } from '@/types'
import { formatDateTime } from '@/utils/format'

const { xs } = useDisplay()
import { scriptChangeLabels } from '@/utils/scriptVersions'

const props = defineProps<{ path?: string; source: ScriptVersionSource }>()
const emit = defineEmits<{ close: []; published: [] }>()
const overview = ref<ScriptReleaseOverview | null>(null)
const onlyFile = ref(Boolean(props.path))
const draftPath = ref(props.path ?? '')
const historyPath = ref(draftPath.value)
const selected = ref<string | null>(null)
const loading = ref(false)
const publishing = ref(false)
const confirm = ref(false)
const error = ref('')
const message = ref('')
const current = computed(() => overview.value?.publications[0]?.commit ?? '')
const options = computed(() => {
  const versions = overview.value?.versions ?? []
  const entries = new Map(versions.map((v) => {
    const kind = overview.value?.pathChanges?.[v.id]
    return [v.id, `${v.id.slice(0, 12)} · ${kind ? `${scriptChangeLabels[kind]} · ` : ''}${v.summary}`]
  }))
  if (props.source === 'snapshot' ? !historyPath.value : !onlyFile.value) {
    for (const item of overview.value?.publications ?? []) {
      if (!entries.has(item.commit)) entries.set(item.commit, `${item.commit.slice(0, 12)} · 历史发布`)
    }
  }
  if (selected.value && !entries.has(selected.value)) entries.set(selected.value, `${selected.value.slice(0, 12)} · 历史发布`)
  return [...entries].map(([value, title]) => ({
    title: value === current.value ? `${title} · 当前发布` : title,
    value,
    props: { disabled: value === current.value },
  }))
})
const selectedVersion = computed(() => overview.value?.versions.find((item) => item.id === selected.value))
const canPublish = computed(() => canWriteWorkspace.value && Boolean(selected.value)
  && selected.value !== current.value && !loading.value && !publishing.value)

function close(value: boolean) {
  if (!value && !publishing.value) emit('close')
}

function selectPublication(commit: string) {
  if (commit === current.value) return
  selected.value = commit
  confirm.value = false
}

async function load(before?: string) {
  if (loading.value || publishing.value) return
  loading.value = true
  error.value = ''
  confirm.value = false
  if (!before) selected.value = null
  try {
    const path = props.source === 'snapshot' ? historyPath.value : onlyFile.value ? props.path : undefined
    const result = await scriptsApi.history(path || undefined, before)
    if (before && overview.value) {
      result.versions = [...overview.value.versions, ...result.versions]
      result.pathChanges = { ...overview.value.pathChanges, ...result.pathChanges }
    }
    overview.value = result
    if (selected.value === current.value) selected.value = null
  } catch (err) {
    if (!before) overview.value = null
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

function filterHistory() {
  historyPath.value = draftPath.value.trim()
  void load()
}

function resetFilter() {
  draftPath.value = ''
  filterHistory()
}

async function publish() {
  if (!selected.value || !canPublish.value) return
  publishing.value = true
  error.value = ''
  message.value = ''
  try {
    const item = await scriptsApi.publish(selected.value)
    if (overview.value) overview.value.publications = [item, ...overview.value.publications].slice(0, 100)
    selected.value = null
    message.value = `已发布 ${item.commit.slice(0, 12)}`
    emit('published')
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    publishing.value = false
    confirm.value = false
  }
}

onMounted(() => load())
</script>

<style scoped>
.version-hash { overflow-wrap: anywhere; }
.publication-history { max-height: 11rem; overflow: auto; }

@media (max-width: 599.98px) {
  .history-filter :deep(.v-input) {
    flex-basis: 100%;
  }
}
</style>
