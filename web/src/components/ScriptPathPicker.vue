<template>
  <v-menu v-model="menu" attach :transition="false" :close-on-content-click="false" :disabled="loading" location="bottom start"
    :activator-props="{ 'aria-haspopup': 'dialog' }" @after-enter="searchField?.focus()">
    <template #activator="{ props }">
      <v-btn ref="trigger" v-bind="props" block variant="outlined" color="surface-variant" class="picker-button"
        :loading="loading" :disabled="loading" :aria-label="$t('执行脚本：') + (modelValue ?? $t('请选择脚本'))"
        :aria-describedby="hintId" append-icon="mdi-menu-down">
        <span class="text-caption text-medium-emphasis">{{ $t('执行脚本') }}</span>
        <span class="d-block text-truncate text-body-2" :title="modelValue ?? undefined">
          {{ modelValue ?? $t('选择脚本目录中的脚本') }}
        </span>
      </v-btn>
    </template>

    <v-card class="picker-panel" role="dialog" :aria-label="$t('选择执行脚本')">
      <v-text-field ref="searchField" v-model="query" :label="$t('搜索脚本名称或路径')" prepend-inner-icon="mdi-magnify"
        clearable density="compact" variant="outlined" hide-details class="ma-3" @keydown.enter.stop.prevent />
      <v-treeview v-if="tree.length" :key="search ? 'search' : 'browse'" :items="tree" :opened="opened" :open-all="Boolean(search)"
        open-on-click activatable active-strategy="single-leaf" density="compact" indent-lines
        :aria-label="$t('脚本目录树')" class="picker-tree" @update:activated="selectPath" @update:opened="updateOpened">
        <template #prepend="{ item }">
          <v-icon :icon="item.children ? 'mdi-folder-outline' : 'mdi-file-code-outline'" size="small" />
        </template>
        <template #title="{ item }">
          <span :title="item.path">{{ item.title }}</span>
        </template>
      </v-treeview>
      <p v-else class="px-4 pb-4 text-body-2 text-medium-emphasis" role="status">
        {{ search ? '没有匹配的脚本' : emptyText }}
      </p>
    </v-card>
  </v-menu>
  <div :id="hintId" class="text-caption text-medium-emphasis mt-1 px-4">{{ hint }}</div>
</template>

<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from 'vue'

interface ScriptNode {
  title: string
  value: string
  path: string
  children?: ScriptNode[]
}

const modelValue = defineModel<string | null>({ required: true })
const props = defineProps<{ paths: string[]; loading: boolean; hint: string; emptyText: string }>()
const hintId = useId()
const menu = ref(false)
const query = ref<string | null>('')
const trigger = ref<{ $el: HTMLButtonElement } | null>(null)
const searchField = ref<{ focus: () => void } | null>(null)
const opened = ref<string[]>([])
const search = computed(() => query.value?.trim().toLowerCase() ?? '')
const folderId = (path: string) => `folder:${path}`

const tree = computed(() => {
  const roots: ScriptNode[] = []
  const directories = new Map<string, ScriptNode[]>()
  for (const path of props.paths) {
    if (search.value && !path.toLowerCase().includes(search.value)) continue
    const parts = path.split('/')
    const title = parts.pop() ?? path
    let nodes = roots
    let parent = ''
    for (const part of parts) {
      parent = parent ? `${parent}/${part}` : part
      let children = directories.get(parent)
      if (!children) {
        children = []
        directories.set(parent, children)
        nodes.push({ title: part, value: folderId(parent), path: parent, children })
      }
      nodes = children
    }
    nodes.push({ title, value: path, path })
  }
  function sort(nodes: ScriptNode[]) {
    nodes.sort((a, b) => Number(Boolean(b.children)) - Number(Boolean(a.children)) || a.title.localeCompare(b.title))
    for (const node of nodes) if (node.children) sort(node.children)
  }
  sort(roots)
  return roots
})

watch(menu, (visible) => {
  query.value = ''
  if (!visible) return
  const parts = modelValue.value?.split('/') ?? []
  opened.value = parts.slice(0, -1).map((_, index) => folderId(parts.slice(0, index + 1).join('/')))
})

function updateOpened(values: string[]) {
  if (!search.value) opened.value = values
}

async function selectPath(values: unknown) {
  const path = Array.isArray(values) ? values[0] : null
  if (typeof path !== 'string' || !props.paths.includes(path)) return
  modelValue.value = path
  menu.value = false
  await nextTick()
  trigger.value?.$el.focus()
}
</script>

<style scoped>
.picker-button {
  justify-content: space-between;
  height: 56px;
  text-align: start;
  letter-spacing: normal;
  text-transform: none;
}

.picker-button :deep(.v-btn__content) {
  display: block;
  min-width: 0;
  overflow: hidden;
}

.picker-panel {
  min-width: min(340px, calc(100vw - 40px));
}

.picker-tree {
  max-height: min(320px, 45vh);
  overflow: auto;
}
</style>
