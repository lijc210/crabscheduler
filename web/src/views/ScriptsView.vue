<template>
  <div class="page-header">
    <div>
      <h1 class="page-title">{{ $t('脚本管理') }}</h1>
      <div class="page-subtitle">{{ canWriteWorkspace ? $t('读取并编辑脚本目录下的文件，保存后立即写回磁盘') : $t('查看脚本目录下的文件') }}</div>
    </div>
    <div class="d-flex flex-wrap ga-2">
      <v-btn variant="tonal" prepend-icon="mdi-eye-off-outline" @click="openFilters">{{ $t('隐藏规则') }}<v-chip v-if="hiddenCount" class="ms-2" size="x-small" variant="flat">
          {{ hiddenCount }}
        </v-chip>
      </v-btn>
      <v-btn v-if="canWriteWorkspace" variant="tonal" prepend-icon="mdi-source-commit"
        :color="dirty || changedPaths.length ? 'warning' : undefined" :disabled="saving || creating" @click="openCommit">{{ $t('提交版本') }}<v-chip v-if="dirty || changedPaths.length" class="ms-2" size="x-small" color="warning" variant="flat">
          {{ changedPaths.length ? $t('') + changedPaths.length + $t(' 个改动') : $t('未保存') }}
        </v-chip>
      </v-btn>
      <v-btn variant="tonal" prepend-icon="mdi-source-branch" @click="openVersions()">
        {{ canWriteWorkspace ? $t('版本与发布') : $t('版本历史') }}
      </v-btn>
      <v-btn v-if="canWriteWorkspace" variant="tonal" prepend-icon="mdi-folder-plus-outline" @click="openCreate('directory')">{{ $t('新建目录') }}</v-btn>
      <v-btn v-if="canWriteWorkspace" color="primary" prepend-icon="mdi-plus" @click="openCreate('script')">{{ $t('新建脚本') }}</v-btn>
    </div>
  </div>

  <v-alert
    v-if="error"
    type="error"
    variant="tonal"
    class="mb-5"
    closable
    @click:close="error = null"
  >
    {{ error }}
  </v-alert>

  <v-row>
    <v-col cols="12" md="4" lg="3">
      <v-card class="surface-card h-100">
        <v-card-title class="px-4 pt-4 d-flex align-center ga-2">
          <div class="min-w-0">
            <div class="section-title">{{ $t('脚本目录') }}</div>
            <div v-if="releaseInfoLoaded" class="text-caption text-medium-emphasis workspace-version-summary"
              :title="currentReleaseTitle">
              <div class="workspace-version-line">
                {{ $t('当前版本：') }}{{ releasedVersion ? releasedVersion.summary || $t('（无版本说明）') : $t('尚未发布') }}
              </div>
              <div class="workspace-version-time">
                {{ releasePublishedAt ? $t('发布于') + formatDateTime(releasePublishedAt) : releasedVersion ? $t('发布时间暂不可用') : '' }}
              </div>
            </div>
          </div>
          <v-spacer />
          <v-chip size="x-small" variant="tonal" color="secondary">{{ scripts.length }}</v-chip>
          <v-btn icon="mdi-refresh" size="small" variant="text" :loading="refreshing"
            :disabled="saving || creating" :aria-label="$t('刷新脚本目录和当前文件')" :title="$t('刷新脚本目录和当前文件')"
            @click="refreshScripts" />
          <v-btn v-if="compact && activeName" size="small" variant="text" aria-controls="script-directory"
            :aria-expanded="directoryOpen" :append-icon="directoryOpen ? 'mdi-chevron-up' : 'mdi-chevron-down'"
            :aria-label="directoryOpen ? $t('收起脚本目录') : $t('展开脚本目录')"
            @click="directoryOpen = !directoryOpen">{{ directoryOpen ? $t('收起') : $t('展开') }}</v-btn>
        </v-card-title>
        <div v-show="!compact || !activeName || directoryOpen" id="script-directory">
          <div class="dir-path px-4 pb-3 mono text-caption">{{ dir || $t('尚未配置脚本目录') }}</div>
          <v-divider />

          <v-progress-linear v-if="loading" indeterminate color="primary" height="2" />

          <v-list v-if="visibleEntries.length" nav density="compact" class="py-1 script-tree" role="group" :aria-label="$t('脚本文件与目录')">
            <v-list-item
              v-for="entry in visibleEntries"
              :key="entry.name"
              tag="div"
              role="button"
              tabindex="0"
              link
              class="w-100 text-left"
              :aria-label="baseName(entry.name)"
              :active="entry.script ? entry.name === activeName : entry.name === currentDirectory"
              :aria-expanded="entry.script ? undefined : expanded.has(entry.name)"
              :style="{ paddingInlineStart: `min(${8 + entry.depth * 12}px, 32%)` }"
              color="primary"
              @click="entry.script ? selectScript(entry.name) : toggleDirectory(entry.name)"
              @keydown.enter.self="entry.script ? selectScript(entry.name) : toggleDirectory(entry.name)"
            >
              <template #prepend>
                <v-icon
                  v-if="!entry.script"
                  :icon="expanded.has(entry.name) ? 'mdi-chevron-down' : 'mdi-chevron-right'"
                  size="16"
                />
                <v-icon
                  :icon="entry.script ? 'mdi-file-code-outline'
                    : expanded.has(entry.name) ? 'mdi-folder-open-outline' : 'mdi-folder-outline'"
                  size="18"
                />
              </template>
              <v-list-item-title class="mono" :title="entry.name">{{ baseName(entry.name) }}</v-list-item-title>
              <v-list-item-subtitle v-if="entry.script">
                {{ formatBytes(entry.script.size) }} · {{ formatRelative(entry.script.modifiedAt) }}
              </v-list-item-subtitle>
              <template #append>
                <v-btn v-if="canWriteWorkspace" icon="mdi-rename-box" variant="text"
                  size="x-small" :aria-label="`重命名${entry.script ? '脚本' : '目录'} ${entry.name}`"
                  :title="entry.script ? '重命名或移动脚本' : '重命名或移动目录（含其中内容）'"
                  @click.stop="openRename(entry)" />
                <v-btn v-if="canWriteWorkspace" icon="mdi-delete-outline" variant="text"
                  size="x-small" color="error" :aria-label="`删除${entry.script ? '脚本' : '目录'} ${entry.name}`"
                  :title="entry.script ? '删除脚本' : '删除目录及其中的所有内容'"
                  @click.stop="openDelete(entry)" />
              </template>
            </v-list-item>
          </v-list>

          <div v-else class="empty-hint text-caption">
            {{ loading ? '正在读取脚本目录…' : hiddenCount ? '所有文件都被隐藏规则过滤了，可在「隐藏规则」中调整。' : '这里还没有文件。' }}
          </div>
        </div>
      </v-card>
    </v-col>

    <v-col cols="12" md="8" lg="9">
      <v-card class="surface-card editor-card">
        <template v-if="activeName">
          <v-card-title class="px-4 px-sm-5 pt-4 d-flex align-center flex-wrap ga-2 text-wrap">
            <v-icon icon="mdi-file-code-outline" size="18" />
            <span ref="editorHeading" tabindex="-1" class="mono break-anywhere editor-heading">{{ activeName }}</span>
            <v-chip v-if="dirty" size="x-small" color="warning" variant="tonal">{{ $t('未保存') }}</v-chip>
            <v-btn size="small" variant="text" @click="openVersions(activeName, true)">{{ $t('脚本历史') }}</v-btn>
            <v-spacer />
            <span class="text-caption text-medium-emphasis">
              {{ formatBytes(currentSize) }} · 修改于 {{ formatDateTime(savedModifiedAt) }}
            </span>
          </v-card-title>

          <v-card-text class="px-4 px-sm-5 pt-2" @keydown="canWriteWorkspace && handleKeydown($event)">
            <v-textarea
              v-model="content"
              :readonly="!canWriteWorkspace"
              class="script-editor mono"
              variant="outlined"
              :rows="compact ? 12 : 20"
              no-resize
              hide-details
              spellcheck="false"
              autocapitalize="off"
              autocomplete="off"
              :aria-label="$t('脚本内容')"
            />
          </v-card-text>

          <v-card-actions v-if="canWriteWorkspace" class="px-5 py-4">
            <v-btn variant="text" prepend-icon="mdi-undo" :disabled="!dirty" @click="resetContent">{{ $t('还原') }}</v-btn>
            <v-spacer />
            <span class="text-caption text-medium-emphasis mr-3 d-none d-sm-inline">{{ $t('Tab 缩进 · Ctrl/⌘ + S 保存') }}</span>
            <v-btn
              color="primary"
              prepend-icon="mdi-content-save"
              :disabled="!dirty"
              :loading="saving"
              @click="save"
            >{{ $t('保存') }}</v-btn>
          </v-card-actions>
        </template>

        <div v-else class="empty-editor">
          <v-icon icon="mdi-file-document-edit-outline" size="44" class="mb-3 text-medium-emphasis" />
          <div class="text-medium-emphasis">从脚本目录选择一个文件{{ canWriteWorkspace ? '开始编辑' : '查看内容' }}</div>
          <div v-if="canWriteWorkspace" class="text-caption text-medium-emphasis mt-1">{{ $t('可新建目录整理脚本，也可以直接在根目录新建脚本。') }}</div>
        </div>
      </v-card>
    </v-col>
  </v-row>

  <v-dialog v-model="filtersOpen" max-width="560" scrollable :persistent="filterSaving">
    <v-card class="surface-card">
      <v-card-title class="px-5 pt-5">{{ $t('隐藏规则') }}</v-card-title>
      <v-card-text class="px-5">
        <p class="text-body-2 text-medium-emphasis mb-4">{{ $t('一行一条通配符，类似') }}<code class="mono">.gitignore</code>{{ $t('。规则对所有工作空间生效；被隐藏的文件仍可被任务执行，只是不出现在脚本列表和选择器中。') }}</p>
        <v-textarea
          v-model="filterText"
          class="filter-text mono"
          :label="$t('隐藏规则')"
          :placeholder="$t('*.pyc\n__pycache__\n# 以 # 开头的行是注释\nmacos/*.log')"
          variant="outlined"          :rows="12"
          no-resize
          hide-details
          spellcheck="false"
          autocapitalize="off"
          autocomplete="off"
          :readonly="!isAdmin"
          :aria-label="$t('隐藏规则，一行一条')"
        />
        <div class="text-caption text-medium-emphasis mt-3 filter-help">
          <div><code>*</code>{{ $t('匹配同一层内的任意字符，') }}<code>?</code>{{ $t('匹配单个字符，') }}<code>**</code>{{ $t('可跨目录；空行和') }}<code>#</code>{{ $t('注释会被忽略。') }}</div>
          <div>{{ $t('不含') }}<code>/</code>{{ $t('的规则匹配任意层级的文件或目录名，例如') }}<code>*.pyc</code>、<code>__pycache__</code>；</div>
          <div>{{ $t('含') }}<code>/</code>{{ $t('的规则匹配相对路径，例如') }}<code>macos/*.log</code>{{ $t('；以') }}<code>/</code>{{ $t('开头则只匹配脚本根目录。') }}</div>
        </div>
        <p v-if="filterError" class="text-error text-body-2 mt-3" role="status">{{ filterError }}</p>
        <p v-else-if="filterInvalid" class="text-error text-body-2 mt-3" role="status">{{ filterInvalid }}</p>
        <p v-else-if="!isAdmin" class="text-caption text-medium-emphasis mt-3">{{ $t('只有管理员可以修改隐藏规则。') }}</p>
      </v-card-text>
      <v-card-actions class="px-5 pb-4">
        <span class="text-caption text-medium-emphasis">
          {{ draftPatterns.length }} 条规则<template v-if="hiddenCount"> · 当前隐藏 {{ hiddenCount }} 个文件</template>
        </span>
        <v-spacer />
        <v-btn v-if="isAdmin" variant="text" :disabled="filterSaving" @click="fillDefaultFilters">{{ $t('填入默认规则') }}</v-btn>
        <v-btn variant="text" :disabled="filterSaving" @click="filtersOpen = false">{{ $t('关闭') }}</v-btn>
        <v-btn v-if="isAdmin" color="primary" :loading="filterSaving" :disabled="!filterDirty || !!filterInvalid"
          @click="saveFilters">{{ $t('保存') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="createOpen" max-width="440" :persistent="creating">
    <v-card class="surface-card">
      <v-card-title class="px-5 pt-5">{{ createKind === 'directory' ? '新建目录' : '新建脚本' }}</v-card-title>
      <v-card-text class="px-5">
        <v-text-field
          v-model="newName"
          :label="createKind === 'directory' ? '目录名' : '文件名'"
          :placeholder="createKind === 'directory' ? '例如 deploy' : 'deploy.sh'"
          autofocus
          hide-details="auto"
          :error-messages="createError"
          @keyup.enter="createEntry"
        />
        <v-select v-model="createParent" :items="directoryOptions" :label="$t('保存位置')" class="mt-3" hide-details />
      </v-card-text>
      <v-card-actions class="px-5 pb-4">
        <v-spacer />
        <v-btn variant="text" :disabled="creating" @click="createOpen = false">{{ $t('取消') }}</v-btn>
        <v-btn color="primary" :loading="creating" @click="createEntry">{{ $t('创建') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="renameOpen" max-width="440" :persistent="renaming">
    <v-card class="surface-card">
      <v-card-title class="px-5 pt-5">重命名{{ renameTarget?.script ? '脚本' : '目录' }}</v-card-title>
      <v-card-text class="px-5">
        <div class="text-caption text-medium-emphasis mono mb-2">{{ renameTarget?.name }}</div>
        <v-text-field
          v-model="renameName"
          :label="$t('新名称')"
          placeholder="deploy.sh"
          autofocus
          hide-details="auto"
          :error-messages="renameError"
          @keyup.enter="confirmRename"
        />
        <v-select v-model="renameParent" :items="directoryOptions" :label="$t('所在目录')" class="mt-3" hide-details />
        <p class="text-caption text-medium-emphasis mt-3">{{ $t('重命名目录会连同其中的文件一起移动。已发布版本中的路径不会自动更新，需要重新提交并发布。') }}</p>
      </v-card-text>
      <v-card-actions class="px-5 pb-4">
        <v-spacer />
        <v-btn variant="text" :disabled="renaming" @click="renameOpen = false">{{ $t('取消') }}</v-btn>
        <v-btn color="primary" :loading="renaming" @click="confirmRename">{{ $t('保存') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="deleteOpen" max-width="480" :persistent="deleting">
    <v-card class="surface-card">
      <v-card-title class="px-5 pt-5">删除{{ deleteTarget?.directory ? '目录' : '脚本' }}？</v-card-title>
      <v-card-text class="px-5 text-medium-emphasis">
        <p class="text-body-2 mb-2">{{ deleteDescription }}</p>
        <p v-if="deleteAffectsOpenFile" class="text-body-2 text-warning mb-2">{{ $t('当前正在编辑的文件也在删除范围内，未保存的修改会一并丢失。') }}</p>
        <p class="text-caption">{{ $t('此操作不可恢复。') }}</p>
      </v-card-text>
      <v-card-actions class="px-5 pb-4">
        <v-spacer />
        <v-btn variant="text" :disabled="deleting" @click="deleteOpen = false">{{ $t('取消') }}</v-btn>
        <v-btn color="error" variant="tonal" :loading="deleting" @click="confirmDelete">{{ $t('删除') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-dialog v-model="confirmOpen" max-width="420">
    <v-card class="surface-card">
      <v-card-title class="px-5 pt-5">{{ $t('放弃未保存的修改？') }}</v-card-title>
      <v-card-text class="px-5 text-medium-emphasis">
        「{{ activeName }}」还有未保存的内容，继续操作会丢失这些修改。
      </v-card-text>
      <v-card-actions class="px-5 pb-4">
        <v-spacer />
        <v-btn variant="text" @click="confirmOpen = false">{{ $t('取消') }}</v-btn>
        <v-btn color="warning" variant="tonal" @click="discardAndContinue">{{ $t('放弃修改') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <ScriptReleaseDialog v-if="versionsOpen" :path="versionPath" :source="versionSource"
    :history-only="historyOnly" @close="versionsOpen = false" @published="loadList" />

  <v-dialog v-model="commitOpen" max-width="500" :persistent="committing">
    <v-card>
      <v-card-title>{{ $t('提交版本') }}</v-card-title>
      <v-card-text>
        <p class="mb-3 text-body-2">
          {{ versionSource === 'snapshot'
            ? '保存当前目录中脚本及依赖的快照。清单相对于上一次提交，不自动发布。'
            : '提交仓库中所有 Git 改动（包括新增和删除，不含 Git 忽略的未跟踪文件）。只创建本地提交，不推送，也不发布。' }}
        </p>
        <v-alert v-if="dirty" type="warning" variant="tonal" class="mb-3">{{ $t('当前脚本尚未保存。请先关闭弹窗并保存。') }}</v-alert>
        <p v-if="checkingChanges" class="mb-3" role="status">{{ $t('正在检查改动…') }}</p>
        <v-alert v-else-if="changesError" type="error" variant="tonal" class="mb-3">{{ changesError }}</v-alert>
        <template v-else-if="changedPaths.length">
          <p class="text-body-2">待提交：{{ changedPaths.length }} 个文件</p>
          <ul class="ps-6 mb-3 change-paths">
            <li v-for="path in changedPaths" :key="path">
              <span v-if="changeKinds.get(path)" class="me-2">{{ changeKinds.get(path) }}</span><code>{{ path }}</code>
            </li>
          </ul>
        </template>
        <p v-else class="mb-3 text-body-2">{{ $t('没有可提交的改动。') }}</p>
        <v-textarea v-model="commitMessage" :label="$t('提交说明')" maxlength="1000" rows="3" auto-grow max-rows="6" autofocus
          :disabled="committing || checkingChanges || !changedPaths.length" :error-messages="commitError" />
      </v-card-text>
      <v-card-actions>
        <v-btn :disabled="committing || checkingChanges" @click="refreshChanges()">{{ $t('刷新清单') }}</v-btn>
        <v-spacer />
        <v-btn :disabled="committing" @click="commitOpen = false">{{ $t('取消') }}</v-btn>
        <v-btn color="primary" variant="flat" :loading="committing" :disabled="!canCommit"
          @click="commitVersion">{{ $t('提交') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

  <v-snackbar v-model="snackbar.open" :color="snackbar.color" timeout="3000" location="bottom right">
    {{ snackbar.message }}
  </v-snackbar>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { useDisplay } from 'vuetify'

import { scriptsApi } from '@/api'
import { canWriteWorkspace, isAdmin } from '@/api/auth'
import { settingsApi } from '@/api/settings'
import ScriptReleaseDialog from '@/components/ScriptReleaseDialog.vue'
import type { GitVersion, ScriptChanges, ScriptFilters, ScriptSummary, ScriptVersionSource } from '@/types'
import { formatBytes, formatDateTime, formatRelative } from '@/utils/format'
import { scriptChangeLabels } from '@/utils/scriptVersions'
import { useI18n } from 'vue-i18n'

const { t } = useI18n()
const scripts = ref<ScriptSummary[]>([])
const hiddenCount = ref(0)
const { smAndDown: compact } = useDisplay()
const directoryOpen = ref(false)
const editorHeading = ref<HTMLElement | null>(null)
const directories = ref<string[]>([])
const expanded = ref(new Set<string>())
const currentDirectory = ref('')
const dir = ref('')
const loading = ref(false)
const refreshing = ref(false)
const error = ref<string | null>(null)
const releasedVersion = ref<GitVersion | null>(null)
const releasePublishedAt = ref<string | null>(null)
const releaseInfoLoaded = ref(false)
const versionSource = ref<ScriptVersionSource>('git')
const versionsOpen = ref(false)
const versionPath = ref<string>()
const historyOnly = ref(false)
const commitOpen = ref(false)
const commitMessage = ref('')
const commitError = ref('')
const committing = ref(false)
const pendingChanges = ref<ScriptChanges>({ paths: [] })
const changedPaths = computed(() => pendingChanges.value.paths)
const changeKinds = computed(() => new Map(pendingChanges.value.changes?.map(({ path, kind }) => [path, scriptChangeLabels[kind]])))
const changesError = ref('')
const checkingChanges = ref(false)
let changesRequest = 0

function openVersions(path?: string, fileHistory = false) {
  versionPath.value = path
  historyOnly.value = fileHistory
  versionsOpen.value = true
}

function openCommit() {
  commitMessage.value = ''
  commitError.value = ''
  commitOpen.value = true
  void refreshChanges()
}

async function refreshChanges() {
  const request = ++changesRequest
  checkingChanges.value = true
  changesError.value = ''
  try {
    const result = await scriptsApi.changes()
    if (request === changesRequest) pendingChanges.value = result
  } catch (err) {
    if (request === changesRequest) {
      pendingChanges.value = { paths: [] }
      changesError.value = messageOf(err)
    }
  } finally {
    if (request === changesRequest) checkingChanges.value = false
  }
}

function refreshChangesOnFocus() {
  if (!commitOpen.value) void refreshChanges()
}

async function commitVersion() {
  if (!commitOpen.value || !canCommit.value || committing.value) return
  committing.value = true
  commitError.value = ''
  try {
    const version = await scriptsApi.commit({
      paths: changedPaths.value, message: commitMessage.value.trim(), revision: pendingChanges.value.revision,
    })
    commitOpen.value = false
    await refreshChanges()
    notify(`已提交 ${version.id.slice(0, 12)}（未发布）`)
  } catch (err) {
    commitError.value = err instanceof Error ? err.message : String(err)
  } finally {
    committing.value = false
  }
}

const activeName = ref<string | null>(null)
const content = ref('')
const savedContent = ref('')
const savedModifiedAt = ref('')
const saving = ref(false)

const createOpen = ref(false)
type EntryKind = 'script' | 'directory'
const createKind = ref<EntryKind>('script')
const createParent = ref('')
const newName = ref('')
const createError = ref('')
const creating = ref(false)

const renameOpen = ref(false)
const renameTarget = ref<TreeEntry | null>(null)
const renameParent = ref('')
const renameName = ref('')
const renameError = ref('')
const renaming = ref(false)

const confirmOpen = ref(false)
const deleteOpen = ref(false)
const deleteTarget = ref<{ name: string; directory: boolean } | null>(null)
const deleting = ref(false)
const snackbar = reactive({ open: false, message: '', color: 'success' as 'success' | 'error' })

function notify(message: string, color: 'success' | 'error' = 'success') {
  snackbar.message = message
  snackbar.color = color
  snackbar.open = true
}

const filtersOpen = ref(false)
// Keep in sync with MAX_SCRIPT_HIDE_PATTERNS / MAX_SCRIPT_HIDE_PATTERN_CHARS in cs-core.
const MAX_HIDE_PATTERNS = 100
const MAX_HIDE_PATTERN_CHARS = 200
const filterText = ref('')
const savedPatterns = ref<string[]>([])
const filterSaving = ref(false)
const filterError = ref('')

function openFilters(): void {
  filterText.value = savedPatterns.value.join('\n')
  filterError.value = ''
  filtersOpen.value = true
}

// Keep in sync with DEFAULT_HIDE_PATTERNS in crates/cs-server/src/script_filters.rs.
const DEFAULT_HIDE_PATTERNS = [
  '__pycache__', '*.pyc', '*.pyo', 'node_modules', '*.tmp', '*.swp', '*.bak', '*~',
]

function fillDefaultFilters(): void {
  filterText.value = DEFAULT_HIDE_PATTERNS.join('\n')
}

async function loadFilters(): Promise<void> {
  try {
    savedPatterns.value = (await settingsApi.getScriptFilters()).hidePatterns
  } catch {
    // Filters are optional: keep the listing usable when the request fails.
  }
}

/// Parse a gitignore-like textarea: one pattern per line, `#` comments and
/// blank lines are ignored, and duplicates are dropped.
const draftPatterns = computed(() => {
  const patterns: string[] = []
  for (const raw of filterText.value.split('\n')) {
    const pattern = raw.trim()
    if (!pattern || pattern.startsWith('#')) continue
    if (!patterns.includes(pattern)) patterns.push(pattern)
  }
  return patterns
})

const filterDirty = computed(() => {
  const draft = draftPatterns.value
  return draft.length !== savedPatterns.value.length
    || draft.some((pattern, index) => pattern !== savedPatterns.value[index])
})

const filterInvalid = computed(() => {
  if (draftPatterns.value.length > MAX_HIDE_PATTERNS) {
    return `隐藏规则不能超过 ${MAX_HIDE_PATTERNS} 条。`
  }
  for (const raw of filterText.value.split('\n')) {
    const pattern = raw.trim()
    if (pattern && pattern.replaceAll('/', '') === '') return t('单条规则不能只包含 /。')
    if (pattern.length > MAX_HIDE_PATTERN_CHARS) {
      return `单条规则不能超过 ${MAX_HIDE_PATTERN_CHARS} 个字符。`
    }
  }
  return ''
})

async function saveFilters(): Promise<void> {
  if (filterSaving.value || !isAdmin.value || filterInvalid.value) return
  filterSaving.value = true
  filterError.value = ''
  try {
    savedPatterns.value = (await settingsApi.saveScriptFilters(draftPatterns.value)).hidePatterns
    filterText.value = savedPatterns.value.join('\n')
    filtersOpen.value = false
    notify(`已保存 ${savedPatterns.value.length} 条隐藏规则`)
    await loadList()
  } catch (err) {
    filterError.value = messageOf(err)
  } finally {
    filterSaving.value = false
  }
}

const currentReleaseTitle = computed(() => releasedVersion.value
  ? `当前版本：${releasedVersion.value.summary || t('（无版本说明）')} · 版本 ID：${releasedVersion.value.id}${releasePublishedAt.value ? ` · 发布于 ${formatDateTime(releasePublishedAt.value)}` : ''}`
  : t('当前空间尚无已发布版本'))

const dirty = computed(() => activeName.value !== null && content.value !== savedContent.value)
const canCommit = computed(() => !dirty.value && !saving.value && !checkingChanges.value &&
  !changesError.value && changedPaths.value.length > 0 && Boolean(commitMessage.value.trim()))
const currentSize = computed(() => new TextEncoder().encode(content.value).length)

const directoryOptions = computed(() => [
  { title: t('根目录'), value: '' },
  ...directories.value.map((name) => ({ title: name, value: name })),
])

interface TreeEntry {
  name: string
  script?: ScriptSummary
}

const deleteDescription = computed(() => {
  const target = deleteTarget.value
  if (!target) return ''
  if (!target.directory) return `将删除脚本「${target.name}」。`
  const prefix = `${target.name}/`
  const files = scripts.value.filter((script) => script.name.startsWith(prefix)).length
  const subdirs = directories.value.filter((name) => name.startsWith(prefix)).length
  return `将删除目录「${target.name}」及其中的 ${files} 个脚本、${subdirs} 个子目录。`
})

const deleteAffectsOpenFile = computed(() => {
  const target = deleteTarget.value
  const active = activeName.value
  if (!target || !active) return false
  return target.directory
    ? active === target.name || active.startsWith(`${target.name}/`)
    : active === target.name
})

const entriesByParent = computed(() => {
  const groups = new Map<string, TreeEntry[]>()
  function add(entry: TreeEntry) {
    const parent = parentPath(entry.name)
    const entries = groups.get(parent)
    if (entries) entries.push(entry)
    else groups.set(parent, [entry])
  }
  for (const name of directories.value) add({ name })
  for (const script of scripts.value) add({ name: script.name, script })
  return groups
})

const visibleEntries = computed(() => {
  const rows: (TreeEntry & { depth: number })[] = []
  function visit(parent: string, depth: number) {
    for (const entry of entriesByParent.value.get(parent) ?? []) {
      rows.push({ ...entry, depth })
      if (!entry.script && expanded.value.has(entry.name)) visit(entry.name, depth + 1)
    }
  }
  visit('', 0)
  return rows
})

let pendingAction: (() => void | Promise<void>) | null = null

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : t('请求失败')
}

function parentPath(name: string): string {
  return name.slice(0, Math.max(0, name.lastIndexOf('/')))
}

function baseName(name: string): string {
  return name.slice(name.lastIndexOf('/') + 1)
}

function expandPath(path: string): void {
  while (path) {
    expanded.value.add(path)
    path = parentPath(path)
  }
}

function toggleDirectory(name: string): void {
  currentDirectory.value = name
  if (!expanded.value.delete(name)) expanded.value.add(name)
}

async function loadList(): Promise<boolean> {
  loading.value = true
  error.value = null
  try {
    const data = await scriptsApi.list()
    scripts.value = data.items
    hiddenCount.value = data.hiddenCount ?? 0
    versionSource.value = data.versionSource ?? 'git'
    releasedVersion.value = data.releasedVersion ?? null
    releasePublishedAt.value = null
    if (releasedVersion.value) {
      try {
        const releaseHistory = await scriptsApi.history()
        releasePublishedAt.value = releaseHistory.publications
          .find((publication) => publication.commit === releasedVersion.value?.id)?.publishedAt ?? null
      } catch {
        // The version remains useful when publication history is unavailable.
      }
    }
    releaseInfoLoaded.value = true
    directories.value = data.directories ?? []
    const available = new Set(directories.value)
    expanded.value = new Set([...expanded.value].filter((name) => available.has(name)))
    if (!available.has(currentDirectory.value)) currentDirectory.value = ''
    dir.value = data.dir
    if (!commitOpen.value) void refreshChanges()
    return true
  } catch (err) {
    error.value = messageOf(err)
    return false
  } finally {
    loading.value = false
  }
}

function refreshScripts(): void {
  if (refreshing.value || saving.value || creating.value) return
  const selectedName = activeName.value
  const refresh = async () => {
    refreshing.value = true
    try {
      const loaded = await loadList()
      if (!loaded || !selectedName) return
      if (scripts.value.some((script) => script.name === selectedName)) {
        await loadScript(selectedName)
      } else {
        activeName.value = null
        content.value = ''
        savedContent.value = ''
        savedModifiedAt.value = ''
        error.value = hiddenCount.value
          ? `脚本「${selectedName}」已不在目录中，可能被隐藏规则过滤或已被删除。`
          : `脚本「${selectedName}」已不在目录中。`
      }
    } finally {
      refreshing.value = false
    }
  }
  withUnsavedGuard(refresh)
}

async function loadScript(name: string): Promise<void> {
  error.value = null
  try {
    const detail = await scriptsApi.get(name)
    activeName.value = detail.name
    currentDirectory.value = parentPath(detail.name)
    expandPath(currentDirectory.value)
    content.value = detail.content
    savedContent.value = detail.content
    savedModifiedAt.value = detail.modifiedAt
  } catch (err) {
    error.value = messageOf(err)
  }
}

function selectScript(name: string): void {
  if (name === activeName.value) {
    void showMobileEditor()
    return
  }
  withUnsavedGuard(async () => {
    await loadScript(name)
    if (activeName.value === name) await showMobileEditor()
  })
}

async function showMobileEditor() {
  if (!compact.value) return
  directoryOpen.value = false
  await nextTick()
  editorHeading.value?.focus({ preventScroll: true })
  editorHeading.value?.scrollIntoView({ block: 'start' })
}

function withUnsavedGuard(action: () => void | Promise<void>): void {
  if (dirty.value) {
    pendingAction = action
    confirmOpen.value = true
    return
  }
  void action()
}

function discardAndContinue(): void {
  confirmOpen.value = false
  const action = pendingAction
  pendingAction = null
  if (action) void action()
}

function resetContent(): void {
  content.value = savedContent.value
}

async function save(): Promise<void> {
  if (!activeName.value || saving.value) return
  saving.value = true
  error.value = null
  try {
    const detail = await scriptsApi.save(activeName.value, content.value)
    content.value = detail.content
    savedContent.value = detail.content
    savedModifiedAt.value = detail.modifiedAt
    notify(`已保存 ${detail.name}`)
    const existing = scripts.value.find((s) => s.name === detail.name)
    if (existing) {
      existing.size = detail.size
      existing.modifiedAt = detail.modifiedAt
    } else {
      scripts.value = [
        ...scripts.value,
        { name: detail.name, size: detail.size, modifiedAt: detail.modifiedAt },
      ].sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()))
    }
    if (!commitOpen.value) void refreshChanges()
  } catch (err) {
    notify(messageOf(err), 'error')
  } finally {
    saving.value = false
  }
}

function openCreate(kind: EntryKind): void {
  const open = () => {
    createKind.value = kind
    createParent.value = currentDirectory.value
    newName.value = ''
    createError.value = ''
    createOpen.value = true
  }
  if (kind === 'script') withUnsavedGuard(open)
  else open()
}

async function createEntry(): Promise<void> {
  if (creating.value) return
  const name = newName.value.trim()
  if (!name) {
    createError.value = createKind.value === 'directory' ? t('请输入目录名') : t('请输入文件名')
    return
  }
  if (/[\\/:]/.test(name)) {
    createError.value = t('请输入名称，使用「保存位置」选择上级目录')
    return
  }

  creating.value = true
  createError.value = ''
  try {
    const path = createParent.value ? `${createParent.value}/${name}` : name
    if (createKind.value === 'directory') {
      const created = await scriptsApi.createDirectory(path)
      await loadList()
      currentDirectory.value = created.name
      expandPath(parentPath(created.name))
      directoryOpen.value = true
      notify(`已创建目录 ${created.name}`)
    } else {
      const detail = await scriptsApi.create(path)
      activeName.value = detail.name
      content.value = detail.content
      savedContent.value = detail.content
      savedModifiedAt.value = detail.modifiedAt
      await loadList()
      currentDirectory.value = parentPath(detail.name)
      expandPath(currentDirectory.value)
      directoryOpen.value = false
      notify(`已创建脚本 ${detail.name}`)
    }
    createOpen.value = false
  } catch (err) {
    notify(messageOf(err), 'error')
  } finally {
    creating.value = false
  }
}

function openRename(entry: TreeEntry): void {
  if (!canWriteWorkspace.value) return
  renameTarget.value = entry
  renameParent.value = parentPath(entry.name)
  renameName.value = baseName(entry.name)
  renameError.value = ''
  renameOpen.value = true
}

async function confirmRename(): Promise<void> {
  const target = renameTarget.value
  if (!target || renaming.value) return
  const name = renameName.value.trim()
  if (!name) {
    renameError.value = t('请输入名称')
    return
  }
  if (/[\\/:]/.test(name)) {
    renameError.value = t('名称不能包含路径分隔符，使用「所在目录」选择位置')
    return
  }
  const to = renameParent.value ? `${renameParent.value}/${name}` : name
  if (to === target.name) {
    renameOpen.value = false
    return
  }
  renaming.value = true
  renameError.value = ''
  try {
    const renamed = await scriptsApi.rename(target.name, to)
    // Keep the open file and the expanded folders on the new path before the
    // refreshed listing prunes them.
    applyRename(target.name, renamed.name)
    const loaded = await loadList()
    renameOpen.value = false
    if (!loaded) {
      notify(error.value ?? t('重命名后刷新列表失败'), 'error')
      return
    }
    notify(`已重命名为 ${renamed.name}`)
  } catch (err) {
    renameError.value = messageOf(err)
  } finally {
    renaming.value = false
  }
}

/** Move the editor, the current directory and the expanded folders with the entry. */
function applyRename(from: string, to: string): void {
  const relocate = (path: string): string => {
    if (path === from) return to
    return path.startsWith(`${from}/`) ? `${to}${path.slice(from.length)}` : path
  }
  if (activeName.value) activeName.value = relocate(activeName.value)
  currentDirectory.value = relocate(currentDirectory.value)
  const next = new Set<string>()
  for (const path of expanded.value) next.add(relocate(path))
  expanded.value = next
  expandPath(parentPath(to))
}

function openDelete(entry: TreeEntry): void {
  if (!canWriteWorkspace.value) return
  deleteTarget.value = { name: entry.name, directory: !entry.script }
  deleteOpen.value = true
}

async function confirmDelete(): Promise<void> {
  const target = deleteTarget.value
  if (!target || deleting.value) return
  deleting.value = true
  try {
    if (target.directory) await scriptsApi.deleteDirectory(target.name)
    else await scriptsApi.delete(target.name)
    const loaded = await loadList()
    if (!loaded) {
      notify(error.value ?? t('删除后刷新列表失败'), 'error')
      return
    }
    if (deleteAffectsOpenFile.value) {
      activeName.value = null
      content.value = ''
      savedContent.value = ''
      savedModifiedAt.value = ''
    }
    deleteOpen.value = false
    notify(`已删除${target.directory ? t('目录') : t('脚本')} ${target.name}`)
  } catch (err) {
    notify(messageOf(err), 'error')
  } finally {
    deleting.value = false
  }
}

function handleKeydown(event: KeyboardEvent): void {
  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
    event.preventDefault()
    if (dirty.value) void save()
    return
  }

  if (event.key !== 'Tab' || !(event.target instanceof HTMLTextAreaElement)) return
  event.preventDefault()
  const el = event.target
  const start = el.selectionStart
  const end = el.selectionEnd
  content.value = `${content.value.slice(0, start)}  ${content.value.slice(end)}`
  void nextTick(() => {
    el.selectionStart = start + 2
    el.selectionEnd = start + 2
  })
}

function handleBeforeUnload(event: BeforeUnloadEvent): void {
  if (!dirty.value) return
  event.preventDefault()
  event.returnValue = ''
}

onMounted(async () => {
  window.addEventListener('beforeunload', handleBeforeUnload)
  window.addEventListener('focus', refreshChangesOnFocus)
  await Promise.all([loadList(), loadFilters()])
  if (!activeName.value && scripts.value.length > 0) {
    await loadScript(scripts.value[0].name)
  }
})

onBeforeUnmount(() => {
  window.removeEventListener('beforeunload', handleBeforeUnload)
  window.removeEventListener('focus', refreshChangesOnFocus)
})
</script>

<style scoped>
.change-paths {
  max-height: 12rem;
  overflow: auto;
  overflow-wrap: anywhere;
}

.hidden-preview {
  max-height: 16rem;
  overflow: auto;
  overflow-wrap: anywhere;
}

.filter-text :deep(textarea) {
  font-family: 'JetBrains Mono', 'SFMono-Regular', ui-monospace, 'Cascadia Code',
    'Roboto Mono', Menlo, Consolas, monospace;
  font-size: 0.82rem;
  line-height: 1.65;
  tab-size: 2;
}

.filter-help code {
  font-family: 'JetBrains Mono', 'SFMono-Regular', ui-monospace, 'Cascadia Code',
    'Roboto Mono', Menlo, Consolas, monospace;
}

.dir-path {
  color: var(--app-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.workspace-version-summary {
  max-width: min(100%, 22rem);
  min-width: 0;
}

.workspace-version-line {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.workspace-version-time {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.editor-card {
  display: flex;
  flex-direction: column;
}

.script-editor :deep(textarea) {
  font-family: 'JetBrains Mono', 'SFMono-Regular', ui-monospace, 'Cascadia Code',
    'Roboto Mono', Menlo, Consolas, monospace;
  font-size: 0.82rem;
  line-height: 1.65;
  tab-size: 2;
}

.empty-editor {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  min-height: 420px;
  padding: 40px 20px;
  text-align: center;
}

.editor-heading {
  scroll-margin-top: 68px;
}

@media (max-width: 959.98px) {
  .script-tree {
    max-height: min(44vh, 24rem);
    overflow: auto;
  }

  .script-tree :deep(.v-list-item) {
    min-height: 48px;
  }

  .empty-editor {
    min-height: 180px;
    padding-block: 24px;
  }
}
</style>
