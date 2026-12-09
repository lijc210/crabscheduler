<template>
  <v-dialog v-model="open" max-width="620" scrollable aria-labelledby="job-group-manager-title">
    <v-card>
      <v-card-title id="job-group-manager-title" class="pt-5 px-6">{{ $t('分组管理') }}</v-card-title>
      <v-card-text class="px-6 break-anywhere">
        <v-alert
          v-if="error"
          type="error"
          variant="tonal"
          density="compact"
          class="mb-4"
          closable
          @click:close="error = null"
        >
          {{ error }}
        </v-alert>

        <div class="d-flex align-start ga-2 mb-4">
          <v-text-field
            v-model="newName"
            :label="$t('新建分组')"
            :placeholder="$t('例如 运维任务')"
            hide-details="auto"
            :disabled="saving"
            @keyup.enter="createGroup"
          />
          <v-btn
            color="primary"
            :loading="saving"
            :disabled="!newName.trim()"
            @click="createGroup"
          >{{ $t('添加') }}</v-btn>
        </div>

        <v-progress-linear v-if="loading" indeterminate class="mb-3" :aria-label="$t('正在加载分组')" />
        <v-list v-else-if="groups.length" density="compact" class="py-0">
          <v-list-item v-for="(group, index) in groups" :key="group.id" class="px-0">
            <v-list-item-title v-if="editingId === group.id" class="d-flex align-center ga-2">
              <v-text-field
                v-model="editingName"
                density="compact"
                variant="outlined"
                hide-details
                :disabled="saving"
                :aria-label="$t('重命名分组') + ' ' + group.name"
                @keyup.enter="saveRename(group)"
                @keyup.esc="cancelRename"
              />
              <v-btn
                icon="mdi-check"
                size="small"
                variant="text"
                color="primary"
                :aria-label="$t('保存分组名称')"
                :disabled="saving"
                @click="saveRename(group)"
              />
              <v-btn
                icon="mdi-close"
                size="small"
                variant="text"
                :aria-label="$t('取消重命名')"
                :disabled="saving"
                @click="cancelRename"
              />
            </v-list-item-title>
            <v-list-item-title v-else class="d-flex align-center ga-2">
              <v-icon icon="mdi-folder-outline" size="small" />
              <span>{{ group.name }}</span>
              <v-chip size="x-small" variant="tonal">{{ group.jobCount }}</v-chip>
            </v-list-item-title>
            <template v-if="editingId !== group.id" #append>
              <template v-if="confirmingId === group.id">
                <span class="text-caption text-medium-emphasis mr-2">
                  {{ group.jobCount ? $t('删除后') + group.jobCount + $t(' 个任务变为未分组') : $t('确认删除？') }}
                </span>
                <v-btn
                  size="small"
                  variant="text"
                  :disabled="saving"
                  @click="deleteTarget = null"
                >{{ $t('取消') }}</v-btn>
                <v-btn
                  size="small"
                  variant="text"
                  color="error"
                  :loading="saving"
                  @click="confirmDelete(group)"
                >{{ $t('删除') }}</v-btn>
              </template>
              <template v-else>
                <v-btn
                  icon="mdi-arrow-up"
                  size="small"
                  variant="text"
                  :aria-label="$t('上移分组')"
                  :disabled="index === 0 || saving"
                  @click="move(index, -1)"
                />
                <v-btn
                  icon="mdi-arrow-down"
                  size="small"
                  variant="text"
                  :aria-label="$t('下移分组')"
                  :disabled="index === groups.length - 1 || saving"
                  @click="move(index, 1)"
                />
                <v-btn
                  icon="mdi-pencil-outline"
                  size="small"
                  variant="text"
                  :aria-label="$t('重命名分组')"
                  :disabled="saving"
                  @click="startRename(group)"
                />
                <v-btn
                  icon="mdi-delete-outline"
                  size="small"
                  variant="text"
                  color="error"
                  :aria-label="$t('删除分组')"
                  :disabled="saving"
                  @click="deleteTarget = group"
                />
              </template>
            </template>
          </v-list-item>
        </v-list>
        <div v-else-if="!loading" class="text-body-2 text-medium-emphasis">{{ $t('还没有分组。新建分组后，可在任务编辑窗口的「分组」中把任务放入分组。') }}</div>
      </v-card-text>
      <v-card-actions class="px-6 pb-5">
        <v-spacer />
        <v-btn variant="text" @click="open = false">{{ $t('关闭') }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>

</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import { jobGroupsApi } from '@/api'
import type { JobGroupView } from '@/types'

const props = defineProps<{
  modelValue: boolean
}>()

const emit = defineEmits<{
  (event: 'update:modelValue', value: boolean): void
  (event: 'changed'): void
}>()

const open = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

const groups = ref<JobGroupView[]>([])
const loading = ref(false)
const saving = ref(false)
const error = ref<string | null>(null)
const newName = ref('')
const editingId = ref<string | null>(null)
const editingName = ref('')
/// Inline confirmation lives inside the list row to avoid stacking dialogs.
const deleteTarget = ref<JobGroupView | null>(null)
const confirmingId = computed(() => deleteTarget.value?.id ?? null)

watch(
  () => props.modelValue,
  (visible) => {
    if (!visible) return
    error.value = null
    newName.value = ''
    editingId.value = null
    deleteTarget.value = null
    void load()
  },
  { immediate: true },
)

async function load() {
  loading.value = true
  try {
    groups.value = await jobGroupsApi.list()
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    loading.value = false
  }
}

async function createGroup() {
  const name = newName.value.trim()
  if (!name || saving.value) return
  saving.value = true
  error.value = null
  try {
    await jobGroupsApi.create(name)
    newName.value = ''
    await load()
    emit('changed')
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}

function startRename(group: JobGroupView) {
  editingId.value = group.id
  editingName.value = group.name
}

function cancelRename() {
  editingId.value = null
  editingName.value = ''
}

async function saveRename(group: JobGroupView) {
  const name = editingName.value.trim()
  if (!name || saving.value) return
  if (name === group.name) {
    cancelRename()
    return
  }
  saving.value = true
  error.value = null
  try {
    await jobGroupsApi.update(group.id, { name })
    cancelRename()
    await load()
    emit('changed')
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}

/// Swap two neighbours and renumber the whole list so orders stay distinct.
async function move(index: number, delta: number) {
  const target = index + delta
  if (target < 0 || target >= groups.value.length || saving.value) return
  const reordered = [...groups.value]
  const [moved] = reordered.splice(index, 1)
  reordered.splice(target, 0, moved)
  saving.value = true
  error.value = null
  try {
    await Promise.all(
      reordered.map((group, position) => (
        group.sortOrder === position + 1
          ? Promise.resolve()
          : jobGroupsApi.update(group.id, { sortOrder: position + 1 })
      )),
    )
    await load()
    emit('changed')
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}

async function confirmDelete(target: JobGroupView) {
  if (saving.value) return
  saving.value = true
  error.value = null
  try {
    await jobGroupsApi.remove(target.id, target.jobCount > 0)
    deleteTarget.value = null
    await load()
    emit('changed')
  } catch (err) {
    error.value = err instanceof Error ? err.message : String(err)
  } finally {
    saving.value = false
  }
}
</script>
