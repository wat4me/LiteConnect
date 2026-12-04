<script setup lang="ts">
import { defineAsyncComponent, nextTick, ref, toRef, computed, onMounted, onBeforeUnmount, watch } from 'vue'
import { addAppEventListener, removeAppEventListener, type AppEvent } from '@/utils/shared/appEvents'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus/es/components/message/index'
import AppIcon from '../components/icons/AppIcon.vue'
import GroupPanel from '../components/connections/GroupPanel.vue'
import ConnectionRow from '../components/connections/ConnectionRow.vue'
import VirtualList from '@/components/common/VirtualList.vue'
import ConnectionsToolbar from '../components/connections/ConnectionsToolbar.vue'
import ToolbarDropdown from '../components/common/ToolbarDropdown.vue'
import type { Connection, Group } from '../env.d.ts'
import { CONNECTION_COLOR_TAGS, getConnectionTagColor, hasConnectionColorTag } from '@/utils/connections/connectionTags'
import { selectConnectionRange, toggleConnectionSelection } from '@/utils/connections/connectionSelection'
import { appConfirm } from '@/composables/app/useAppDialog'
import { useConnectionList } from '@/composables/connections/useConnectionList'
import { useBatchTest } from '@/composables/connections/useBatchTest'
import { normalizeConnectionSortMode, type ConnectionSortMode } from '@shared/connectionSort'
import { KNOWLEDGE_GROUPS_ENABLED, type KnowledgeGroup } from '@shared/aiKnowledgeGroups'
import { AI_WORKSPACE_MAX_HOSTS } from '@shared/aiWorkspace'
import type { AiTerminalAttachment, AiTerminalConversation } from '@/domain/ai/chat'
import { measureRendererModule } from '@/composables/app/rendererPerformance'

const AiKnowledgeGroupDialog = defineAsyncComponent(() => import('../components/ai/AiKnowledgeGroupDialog.vue'))
const AiKnowledgeGroupEditor = defineAsyncComponent(() => import('../components/ai/AiKnowledgeGroupEditor.vue'))
const selectingKnowledge = ref(false), showKnowledgeGroup = ref(false), knowledgeSelection = ref<string[]>([])
const knowledgeGroupId = ref<string>()
function knowledgeGroupSaved(group?: KnowledgeGroup) {
  showKnowledgeGroup.value = false; selectingKnowledge.value = false; knowledgeSelection.value = []
  knowledgeGroupId.value = group?.id
}
const ConnectionForm = defineAsyncComponent(() => import('../components/connections/ConnectionForm.vue'))
const CredentialManagerModal = defineAsyncComponent(() => import('../components/connections/CredentialManagerModal.vue'))
// One shared promise so idle prefetch and the first click never import twice.
let aiWorkspaceModule: Promise<typeof import('../components/connections/ConnectionsAiWorkspace.vue')> | null = null
function loadAiWorkspaceModule() {
  aiWorkspaceModule ??= measureRendererModule('ai-load', () => import('../components/connections/ConnectionsAiWorkspace.vue'))
    .catch((error) => { aiWorkspaceModule = null; throw error })
  return aiWorkspaceModule
}
const ConnectionsAiWorkspace = defineAsyncComponent(loadAiWorkspaceModule)

const { t } = useI18n()

const emit = defineEmits<{
  (e: 'connect', connectionId: string): void
  (e: 'cancel-connect', connectionId: string): void
  (e: 'connection-saved', connection: Connection): void
  (e: 'open-settings', tab?: 'network'): void
  (e: 'show-ai-terminal', conversation: AiTerminalConversation): void
  (e: 'show-ai-only'): void
  (e: 'select-ai-tab'): void
  (e: 'select-connections'): void
}>()

const props = withDefaults(defineProps<{
  active?: boolean
  initialData?: {
    connections: Connection[]
    groups: Group[]
  } | null
  initialDataPending?: boolean
  connectingConnectionIds?: Set<string>
  connectionStages?: Record<string, import('@shared/sshConnectionProgress').SshConnectionStage>
  connectionErrors?: Record<string, string>
  aiTerminalPanel?: InstanceType<typeof ConnectionsAiWorkspace>['$props']['terminalPanel']
  aiTabActive?: boolean
}>(), {
  active: true,
  initialData: null,
  initialDataPending: false,
  connectingConnectionIds: () => new Set<string>(),
  aiTabActive: undefined,
})

const showForm = ref(false)
const editingConnection = ref<Connection | null>(null)
const showCredentialManager = ref(false)
const pageRootRef = ref<HTMLElement | null>(null)
watch(() => props.active, active => {
  if (!active) { showKnowledgeGroup.value = false; knowledgeGroupId.value = undefined; selectingKnowledge.value = false; knowledgeSelection.value = [] }
})
const connectionsListRef = ref<HTMLElement | null>(null)
const toolbarRef = ref<InstanceType<typeof ConnectionsToolbar> | null>(null)
const virtualListRef = ref<{ scrollToIndex: (index: number) => void; resetScroll: () => void } | null>(null)
const connectionKey = (connection: Connection) => connection.id

const selectedConnectionIds = ref<string[]>([])
const lastSelectedId = ref<string | null>(null)
const aiWorkspaceMounted = ref(false)
const aiWorkspaceOpen = ref(false)
const showStandaloneAi = computed(() => aiWorkspaceOpen.value && (props.aiTabActive ?? true))
const aiWorkspaceRef = ref<InstanceType<typeof ConnectionsAiWorkspace> | null>(null)
const aiWorkspaceRefreshToken = ref(0)
const pendingAiOpening = ref<Connection[] | AiTerminalAttachment | null>(null)
let aiReturnFocus: HTMLElement | null = null

const selectedIdSet = computed(() => new Set(selectedConnectionIds.value))
const selectedConnections = computed(() =>
  selectedConnectionIds.value.flatMap((id) => connections.value.find((c) => c.id === id) || []),
)
function removeSelectedConnection(connectionId: string) {
  selectedConnectionIds.value = selectedConnectionIds.value.filter((id) => id !== connectionId)
  if (selectedConnectionIds.value.length === 0) {
    lastSelectedId.value = null
  }
}

function clearSelection(): boolean {
  if (selectedConnectionIds.value.length === 0) return false
  selectedConnectionIds.value = []
  lastSelectedId.value = null
  return true
}

function applySelectionResult(result: { ids: string[]; lastSelectedId: string | null; limitExceeded: boolean }) {
  if (result.limitExceeded) {
    ElMessage.warning(t('ai.workspace.selectionLimit', { count: AI_WORKSPACE_MAX_HOSTS }))
  }
  selectedConnectionIds.value = result.ids
  lastSelectedId.value = result.lastSelectedId
}

/** Checkbox, Ctrl/Shift-click, or clicking any row while selection is active updates the checked set. */
function onSelectConnection(connectionId: string, modifiers: { ctrl: boolean; shift: boolean }) {
  if (!modifiers.ctrl && !modifiers.shift && selectedConnectionIds.value.length === 0) return

  if (modifiers.shift) {
    const visibleIds = filteredConnections.value.map((c) => c.id)
    applySelectionResult(
      selectConnectionRange(selectedConnectionIds.value, visibleIds, lastSelectedId.value, connectionId, AI_WORKSPACE_MAX_HOSTS),
    )
    return
  }

  applySelectionResult(
    toggleConnectionSelection(selectedConnectionIds.value, connectionId, AI_WORKSPACE_MAX_HOSTS),
  )
}

function showAiWorkspace() {
  if (!showStandaloneAi.value && document.activeElement instanceof HTMLElement && pageRootRef.value?.contains(document.activeElement)) {
    aiReturnFocus = document.activeElement
  }
  aiWorkspaceMounted.value = true
  aiWorkspaceOpen.value = true
  emit('select-ai-tab')
}

function closeAiWorkspace() {
  aiWorkspaceOpen.value = false
  pendingAiOpening.value = null
  restoreConnectionsFocus()
}

function returnToConnections() {
  if (props.aiTabActive === undefined) {
    closeAiWorkspace()
    return
  }
  emit('select-connections')
  restoreConnectionsFocus()
}

function restoreConnectionsFocus() {
  const focusTarget = aiReturnFocus
  aiReturnFocus = null
  void nextTick(() => {
    if (!props.active || showStandaloneAi.value) return
    const target = focusTarget?.checkVisibility() ? focusTarget : pageRootRef.value?.querySelector<HTMLElement>('.ai-entry[data-view=ai-chats]')
    target?.focus({ preventScroll: true })
  })
}

function openAiChatForConnections(hosts: Connection[]) {
  if (hosts.length) pendingAiOpening.value = hosts
  else aiWorkspaceRef.value?.showSessions()
  showAiWorkspace()
}

function openAiDraftFromTerminal(attachment: AiTerminalAttachment) {
  pendingAiOpening.value = attachment
  showAiWorkspace()
}

/** A row inside the multi-selection speaks for the whole selection; any other row stays single-host. */
function onAiFromRow(connectionId: string) {
  if (selectedConnections.value.length > 1 && selectedIdSet.value.has(connectionId)) {
    openAiChatForConnections(selectedConnections.value)
    return
  }
  const conn = connections.value.find((c) => c.id === connectionId)
  if (conn) openAiChatForConnections([conn])
}

/** Group context menu: the whole subtree, capped to what one AI session can manage. */
function onAiForGroup(connectionIds: string[]) {
  const hosts = connectionIds.flatMap((id) => connections.value.find((c) => c.id === id) || [])
  if (!hosts.length) return
  if (hosts.length > AI_WORKSPACE_MAX_HOSTS) {
    ElMessage.warning(t('ai.workspace.selectionLimit', { count: AI_WORKSPACE_MAX_HOSTS }))
  }
  openAiChatForConnections(hosts.slice(0, AI_WORKSPACE_MAX_HOSTS))
}

watch([aiWorkspaceRef, () => aiWorkspaceRef.value?.busy, showStandaloneAi, pendingAiOpening], ([workspace, busy, visible, target]) => {
  if (!visible || !workspace || busy || !target) return
  pendingAiOpening.value = null
  if (Array.isArray(target)) void workspace.openForConnections(target)
  else if (!workspace.openDraftFromTerminal(target)) ElMessage.warning(t('connections.aiDraftTerminalUnavailable'))
}, { flush: 'post' })

function hasAiConversation(sessionId: string) {
  return !!aiWorkspaceRef.value?.hasConversation(sessionId)
}

function revealAiConversation(sessionId: string) {
  if (!aiWorkspaceRef.value?.revealConversation(sessionId)) return
  pendingAiOpening.value = null
  showAiWorkspace()
}

const DENSITY_KEY = 'LiteConnect.connections.density'
const compactList = ref(false)
try { compactList.value = localStorage.getItem(DENSITY_KEY) === 'compact' } catch { /* Keep the standard view if storage is unavailable. */ }
watch(compactList, compact => {
  try { localStorage.setItem(DENSITY_KEY, compact ? 'compact' : 'standard') } catch { /* The current view remains usable without persistence. */ }
})

/** useCount / lastConnected display & sort; default on */
const usageStatsEnabled = ref(true)
let sortModeReady = false
let persistedSortMode: ConnectionSortMode = 'manual'
let queuedSortMode: ConnectionSortMode = 'manual'
let sortSaveRevision = 0
let sortSaveQueue: Promise<void> = Promise.resolve()

function onUsageStatsSettingsChange(e: AppEvent<'connection-usage-stats-settings-change'>) {
  const detail = e.detail
  if (typeof detail?.enabled === 'boolean') {
    usageStatsEnabled.value = detail.enabled
  }
}

onMounted(async () => {
  const [usageResult, settingsResult] = await Promise.allSettled([
    window.LiteConnect.getConnectionUsageStatsEnabled(),
    window.LiteConnect.getAllSettings(),
  ])
  usageStatsEnabled.value = usageResult.status === 'fulfilled' ? usageResult.value : true
  const storedMode = settingsResult.status === 'fulfilled'
    ? settingsResult.value.connectionSortMode
    : 'manual'
  persistedSortMode = normalizeConnectionSortMode(storedMode, usageStatsEnabled.value)
  queuedSortMode = persistedSortMode
  sortMode.value = persistedSortMode
  sortModeReady = true
  addAppEventListener('connection-usage-stats-settings-change', onUsageStatsSettingsChange)
  scheduleAiWorkspacePrefetch()
})

// The AI workspace chunk is large (chat pane, markdown, styles); warming it while idle keeps
// the first "AI 会话" click from stalling on download + parse.
let aiPrefetchHandle: number | null = null
function scheduleAiWorkspacePrefetch() {
  const run = () => { aiPrefetchHandle = null; void loadAiWorkspaceModule().catch(() => { /* retried on click */ }) }
  aiPrefetchHandle = typeof window.requestIdleCallback === 'function'
    ? window.requestIdleCallback(run, { timeout: 5000 })
    : window.setTimeout(run, 1500)
}

onBeforeUnmount(() => {
  if (aiPrefetchHandle !== null) {
    if (typeof window.cancelIdleCallback === 'function') window.cancelIdleCallback(aiPrefetchHandle)
    else window.clearTimeout(aiPrefetchHandle)
  }
  removeAppEventListener('connection-usage-stats-settings-change', onUsageStatsSettingsChange)
})

watch(usageStatsEnabled, (enabled) => {
  if (!enabled && (sortMode.value === 'recent' || sortMode.value === 'frequent')) {
    selectSortMode('manual')
  }
})

function selectSortMode(mode: ConnectionSortMode) {
  const next = normalizeConnectionSortMode(mode, usageStatsEnabled.value)
  sortMode.value = next
  if (!sortModeReady || next === queuedSortMode) return
  queuedSortMode = next
  const revision = ++sortSaveRevision
  sortSaveQueue = sortSaveQueue
    .catch(() => {})
    .then(async () => {
      try {
        await window.LiteConnect.setManySettings({ connectionSortMode: next })
        persistedSortMode = next
      } catch (err: any) {
        if (revision === sortSaveRevision) {
          queuedSortMode = persistedSortMode
          sortMode.value = persistedSortMode
        }
        ElMessage.error(err?.message || t('connections.sortSaveFailed'))
      }
    })
}

function onConnectFromRow(connectionId: string) {
  if (props.connectingConnectionIds.has(connectionId)) return
  // Optimistic stats so list shows useCount / lastConnected without reload
  if (usageStatsEnabled.value) {
    const now = Date.now()
    connections.value = connections.value.map((c) =>
      c.id === connectionId
        ? { ...c, useCount: (c.useCount || 0) + 1, lastConnectedAt: now }
        : c,
    )
  }
  emit('connect', connectionId)
}

const list = useConnectionList({
  initialData: toRef(props, 'initialData'),
  initialDataPending: toRef(props, 'initialDataPending'),
  pageRootRef,
  connectionsListRef,
  getSearchInput: () => toolbarRef.value?.searchInputRef ?? null,
  isModalOpen: () => showStandaloneAi.value || showForm.value || showCredentialManager.value,
  onConnect: onConnectFromRow,
  onToggleSelect: (connectionId) => onSelectConnection(connectionId, { ctrl: true, shift: false }),
  onClearSelection: clearSelection,
  revealConnection: index => virtualListRef.value?.scrollToIndex(index),
})

const {
  connections,
  groups,
  activeGroupId,
  smartView,
  inSmartView,
  searchQuery,
  searchScope,
  reorderDisabled,
  getConnectionGroupName,
  colorTagFilter,
  sortMode,
  importing,
  listKeyboardIndex,
  onRowMouseEnter,
  dragConnId,
  dropInsertIndex,
  connectionCounts,
  smartViewCounts,
  usedColorTags,
  activeGroupName,
  filteredConnections,
  crossGroupSearchHits,
  groupConnectionTotal,
  loadData,
  onSelectGroup,
  onSelectSmartView,
  expandSearchToAllGroups,
  onAddGroup,
  onRenameGroup,
  onMoveGroup,
  onDeleteGroup,
  onSetDefault,
  onReorderGroups,
  onMoveConnection,
  onConnDragStart,
  onConnDragEnd,
  onConnRowDragOver,
  onConnListDragLeave,
  onConnRowDrop,
  togglePin,
  clearFilters,
  handleExport,
  handleImport,
} = list

watch([activeGroupId, smartView, searchQuery, searchScope, colorTagFilter, sortMode], () => {
  virtualListRef.value?.resetScroll()
}, { flush: 'post' })

async function onOpenInNewWindow(connectionId: string) {
  try {
    await window.LiteConnect.openConnectionWindow(connectionId)
  } catch (err: any) {
    ElMessage.error(err?.message || t('connections.openInNewWindowFailed'))
  }
}

const { batchTesting, onTestConnection, onBatchTestGroup, getTestStatus } = useBatchTest(filteredConnections)

function onAddConnection() {
  editingConnection.value = null
  showForm.value = true
}

function generateCopyName(originalName: string): string {
  const existingNames = connections.value.map(c => c.name)
  const match = originalName.match(/^(.+?)\s*\((\d+)\)$/)
  let baseName = originalName.trim()
  let counter = 1

  if (match) {
    baseName = match[1].trim()
    counter = parseInt(match[2]) + 1
  }

  while (existingNames.includes(`${baseName} (${counter})`)) {
    counter++
  }
  return `${baseName} (${counter})`
}

async function onCopyConnection(conn: Connection) {
  const secrets = conn.id
    ? await window.LiteConnect.getConnectionSecrets(conn.id)
    : {
        password: conn.password || '',
        privateKey: conn.privateKey || '',
        jumpPassword: conn.jumpPassword || '',
        jumpPrivateKey: conn.jumpPrivateKey || '',
      }
  editingConnection.value = {
    ...conn,
    id: '',
    password: secrets.password,
    privateKey: secrets.privateKey,
    jumpPassword: secrets.jumpPassword,
    jumpPrivateKey: secrets.jumpPrivateKey,
    hasPrivateKey: !!secrets.privateKey,
    hasJumpPassword: !!secrets.jumpPassword,
    hasJumpPrivateKey: !!secrets.jumpPrivateKey,
    name: generateCopyName(conn.name),
    createdAt: 0,
    updatedAt: 0,
  }
  showForm.value = true
}

function onEditConnection(conn: Connection) {
  editingConnection.value = { ...conn }
  showForm.value = true
}

async function onDeleteConnection(connectionId: string) {
  const conn = connections.value.find((c) => c.id === connectionId)
  if (!conn) return
  try {
    await appConfirm({
      title: t('connections.deleteTitle'),
      message: t('connections.deleteMessage', { name: conn.name }),
      detail: t('connections.deleteDetail'),
      confirmText: t('common.delete'),
      danger: true,
      tone: 'danger',
    })
    await window.LiteConnect.deleteConnection(connectionId)
    if (selectedIdSet.value.has(connectionId)) {
      removeSelectedConnection(connectionId)
    }
    ElMessage.success(t('connections.deleted'))
    await loadData()
    aiWorkspaceRefreshToken.value++
  } catch {}
}

async function onFormSaved(
  savedConnection: Connection,
  meta?: { continueCreating?: boolean },
) {
  await loadData()
  aiWorkspaceRefreshToken.value++
  const refreshed = connections.value.find((conn) => conn.id === savedConnection.id) || savedConnection
  emit('connection-saved', refreshed)
  if (meta?.continueCreating) {
    // Keep dialog open for continuous create / copy; form resets itself
    return
  }
  showForm.value = false
  editingConnection.value = null
}

function onFormCancel() {
  showForm.value = false
  editingConnection.value = null
}

const filteredCount = computed(() => filteredConnections.value.length)
const allConnectionsActive = computed(() => !smartView.value && searchScope.value === 'all')
const sortItems = computed(() => [
  { id: 'manual', label: t('connections.sortManual'), disabled: smartView.value === 'recent' },
  ...(usageStatsEnabled.value ? [
    { id: 'recent', label: t('connections.sortRecent') },
    { id: 'frequent', label: t('connections.sortFrequent'), disabled: smartView.value === 'recent' },
  ] : []),
])
const displayedSort = computed(() => smartView.value === 'recent' ? 'recent' : sortMode.value)
const colorFilterItems = computed(() => CONNECTION_COLOR_TAGS.map(tag => ({
  id: tag.id, label: tag.id ? tag.label : t('connections.all'),
  color: tag.id ? tag.color : undefined,
})))
const activeColorTag = computed(() => CONNECTION_COLOR_TAGS.find(tag => tag.id && tag.id === colorTagFilter.value))

defineExpose({
  aiWorkspaceOpen,
  closeAiWorkspace,
  openAiDraftFromTerminal,
  activeAiConversation: computed(() => aiWorkspaceRef.value?.activeAiConversation || null),
  sendTerminalSelection: (conversation: AiTerminalConversation, text: string, mode: 'send' | 'insert') =>
    aiWorkspaceRef.value?.sendTerminalSelection(conversation, text, mode) === true,
  loadData,
  editConnection(connection: Connection) {
    if (showStandaloneAi.value) returnToConnections()
    onEditConnection(connection)
  },
  hasAiConversation,
  revealAiConversation,
})
</script>

<template>
  <div ref="pageRootRef" class="connections-page">
    <GroupPanel
      :inert="showStandaloneAi"
      :groups="groups"
      :active-group-id="activeGroupId"
      :smart-view="smartView"
      :all-connections-active="allConnectionsActive"
      :connection-counts="connectionCounts"
      :smart-view-counts="smartViewCounts"
      :used-color-tags="usedColorTags"
      :connections="connections"
      :connecting-connection-ids="connectingConnectionIds"
      :connection-errors="connectionErrors"
      :ai-conversation-count="aiWorkspaceRef?.openCount || 0"
      :ai-pending-count="aiWorkspaceRef?.pendingCount || 0"
      @open-ai="openAiChatForConnections([])"
      @ai-group="onAiForGroup"
      @cancel-connect="emit('cancel-connect', $event)"
      @select="onSelectGroup"
      @select-smart="onSelectSmartView"
      @select-all="expandSearchToAllGroups"
      @add="onAddGroup"
      @rename="onRenameGroup"
      @move-group="onMoveGroup"
      @delete="onDeleteGroup"
      @set-default="onSetDefault"
      @reorder="onReorderGroups"
      @move-connection="onMoveConnection"
      @connect="onConnectFromRow"
      @pin="togglePin"
    />

    <div class="connections-main" :inert="showStandaloneAi">
      <ConnectionsToolbar
        ref="toolbarRef"
        :active-group-name="activeGroupName"
        :search-query="searchQuery"
        :search-scope="searchScope"
        :in-smart-view="inSmartView"
        :heading-icon="smartView === 'pinned' ? 'pin' : smartView === 'recent' ? 'history' : inSmartView ? 'list' : allConnectionsActive ? 'home-grid' : 'folder'"
        :batch-testing="batchTesting"
        :filtered-count="filteredCount"
        :total-count="groupConnectionTotal"
        :importing="importing"
        :filters-active="!!(searchQuery || colorTagFilter)"
        @update:search-query="searchQuery = $event"
        @batch-test="onBatchTestGroup"
        @import="handleImport"
        @export="handleExport"
        @credentials="showCredentialManager = true"
        @add="onAddConnection"
        @clear-filters="clearFilters"
      >
      <template #filters>
        <button v-if="KNOWLEDGE_GROUPS_ENABLED" type="button" class="ui-btn ui-btn-sm knowledge-select-toggle" :aria-pressed="selectingKnowledge" @click="selectingKnowledge = !selectingKnowledge; knowledgeSelection = []">{{ t(selectingKnowledge ? 'common.cancel' : 'ai.knowledge.group.select') }}</button>
        <button v-if="KNOWLEDGE_GROUPS_ENABLED && selectingKnowledge" type="button" class="ui-btn ui-btn-sm knowledge-create-selected" :disabled="!knowledgeSelection.length" @click="showKnowledgeGroup = true">{{ t('ai.knowledge.group.create') }} ({{ knowledgeSelection.length }})</button>
      <div class="filter-bar">
        <div v-if="!smartView?.startsWith('tag:')" class="color-filter">
          <ToolbarDropdown
            class="tag-filter" :model-value="colorTagFilter"
            :label="t('connections.filterByTag')" :items="colorFilterItems"
            :aria-label="t('connections.filterByTag')" menu-class="tag-filter-menu" teleport
            @select="colorTagFilter = $event"
          />
          <span v-if="activeColorTag" class="active-tag">
            <span class="tag-filter-swatch" :style="{ background: activeColorTag.color }" aria-hidden="true"></span>
            <span>{{ activeColorTag.label }}</span>
            <button type="button" class="active-tag-clear ui-icon-btn ui-icon-btn-sm ui-icon-btn-close" :title="t('connections.clearColorFilter')" :aria-label="t('connections.clearColorFilter')" @click="colorTagFilter = ''"><AppIcon name="close" size="xs" /></button>
          </span>
        </div>
        <div class="sort-bar">
          <ToolbarDropdown
            class="sort-control" :model-value="displayedSort"
            :label="sortItems.find(item => item.id === displayedSort)?.label || t('connections.sortManual')"
            :aria-label="t('connections.sortLabel')" :items="sortItems" menu-class="sort-menu" teleport
            @select="selectSortMode($event as ConnectionSortMode)"
          />
        </div>
        <div class="density-switch ui-btn-group" role="group" :aria-label="t('connections.listDensity')">
          <button type="button" class="ui-btn ui-btn-ghost ui-btn-xs" :class="{ active: !compactList }" :aria-pressed="!compactList" :title="t('connections.standardListHint')" @click="compactList = false">{{ t('connections.standardList') }}</button>
          <button type="button" class="ui-btn ui-btn-ghost ui-btn-xs" :class="{ active: compactList }" :aria-pressed="compactList" :title="t('connections.compactListHint')" @click="compactList = true">{{ t('connections.compactList') }}</button>
        </div>
      </div>

      </template>
      </ConnectionsToolbar>
      <button
        v-if="crossGroupSearchHits > 0 && filteredCount === 0"
        type="button"
        class="cross-group-hint ui-btn ui-btn-sm"
        @click="expandSearchToAllGroups"
      >
        {{ t('connections.expandSearchAll', { count: crossGroupSearchHits }) }}
      </button>
      <p v-else-if="crossGroupSearchHits > 0" class="cross-group-hint-inline">
        <button type="button" class="cross-group-link ui-btn ui-btn-ghost ui-btn-xs" @click="expandSearchToAllGroups">
          {{ t('connections.expandSearchAll', { count: crossGroupSearchHits }) }}
        </button>
      </p>


      <div
        ref="connectionsListRef"
        class="connections-list"
        :class="{ compact: compactList }"
        @dragleave="onConnListDragLeave"
      >
        <VirtualList
          ref="virtualListRef"
          :items="filteredConnections"
          :item-key="connectionKey"
          :estimated-size="compactList ? 32 : 46"
          :gap="compactList ? 2 : 4"
          :scroll-container="connectionsListRef"
          :pinned-key="dragConnId"
          v-slot="{ item: conn, index }"
        >
        <div
          class="connection-row-wrap"
          :data-conn-index="index"
          :class="{
            'drop-before': !reorderDisabled && dropInsertIndex === index && dragConnId && dragConnId !== conn.id,
            'is-dragging-source': dragConnId === conn.id,
            'knowledge-selectable': selectingKnowledge,
          }"
          @dragover="!reorderDisabled && onConnRowDragOver($event, index)"
          @drop="onConnRowDrop"
          @mouseenter="onRowMouseEnter(index)"
        >
          <input v-if="selectingKnowledge" v-model="knowledgeSelection" type="checkbox" class="connection-knowledge-checkbox" :value="conn.id" :aria-label="t('ai.workspace.selectNamed', { name: conn.name })" />
          <ConnectionRow
            :connection="conn"
            :compact="compactList"
            :test-status="getTestStatus(conn.id)"
            :reorder-disabled="reorderDisabled"
            :group-name="searchScope === 'all' || inSmartView || conn.group !== activeGroupId ? getConnectionGroupName(conn) : undefined"
            :keyboard-active="listKeyboardIndex === index"
            :selected="selectedIdSet.has(conn.id)"
            :multi-selecting="selectedConnections.length > 0"
            :ai-selection-count="selectedConnections.length > 1 && selectedIdSet.has(conn.id) ? selectedConnections.length : 0"
            :show-usage-stats="usageStatsEnabled"
            :connecting="connectingConnectionIds.has(conn.id)"
            :connection-stage="connectionStages?.[conn.id]"
            :connection-error="connectionErrors?.[conn.id]"
            @select="onSelectConnection"
            @ai="onAiFromRow"
            @cancel-connect="emit('cancel-connect', $event)"
            @connect="onConnectFromRow"
            @test="onTestConnection"
            @edit="onEditConnection"
            @delete="onDeleteConnection"
            @copy="onCopyConnection"
            @pin="togglePin"
            @open-window="onOpenInNewWindow"
            @drag-start="onConnDragStart"
            @drag-end="onConnDragEnd"
          />
        </div>
        </VirtualList>
        <div
          v-if="filteredConnections.length > 0 && dragConnId && !reorderDisabled"
          class="connection-row-wrap drop-tail"
          :class="{ 'drop-before': dropInsertIndex === filteredConnections.length }"
          @dragover="onConnRowDragOver($event, filteredConnections.length)"
          @drop="onConnRowDrop"
        ></div>

        <div v-if="filteredConnections.length === 0" class="ui-empty empty-connections">
          <div class="ui-empty-icon" aria-hidden="true">
            <AppIcon name="monitor" size="xl" />
          </div>
          <template v-if="searchQuery || colorTagFilter">
            <p class="ui-empty-title">{{ t('connections.emptyFilteredTitle') }}</p>
            <p class="ui-empty-desc">{{ t('connections.emptyFilteredDesc') }}</p>
            <div class="ui-empty-actions">
              <button
                v-if="crossGroupSearchHits > 0"
                type="button"
                class="ui-btn ui-btn-primary"
                @click="expandSearchToAllGroups"
              >
                {{ t('connections.expandSearchAll', { count: crossGroupSearchHits }) }}
              </button>
              <button type="button" class="ui-btn" @click="clearFilters">{{ t('connections.clearFilters') }}</button>
            </div>
          </template>
          <template v-else-if="smartView === 'pinned'">
            <p class="ui-empty-title">{{ t('connections.emptySmartPinnedTitle') }}</p>
            <p class="ui-empty-desc">{{ t('connections.emptySmartPinnedDesc') }}</p>
          </template>
          <template v-else-if="smartView === 'recent'">
            <p class="ui-empty-title">{{ t('connections.emptySmartRecentTitle') }}</p>
            <p class="ui-empty-desc">{{ t('connections.emptySmartRecentDesc') }}</p>
          </template>
          <template v-else-if="smartView?.startsWith('tag:')">
            <p class="ui-empty-title">{{ t('connections.emptySmartTagTitle') }}</p>
            <p class="ui-empty-desc">{{ t('connections.emptySmartTagDesc') }}</p>
          </template>
          <template v-else>
            <p class="ui-empty-title">{{ t('connections.emptyGroupTitle', { name: activeGroupName }) }}</p>
            <p class="ui-empty-desc">{{ t('connections.emptyGroupDesc') }}</p>
            <div class="ui-empty-actions">
              <button type="button" class="ui-btn ui-btn-primary" @click="onAddConnection">
                <AppIcon name="plus" size="sm" />
                {{ t('connections.newConnection') }}
              </button>
              <button type="button" class="ui-btn" :disabled="importing" @click="handleImport">
                {{ t('connections.import') }}
              </button>
              <button type="button" class="ui-btn" @click="showCredentialManager = true">
                {{ t('connections.addCredentialsFirst') }}
              </button>
            </div>
          </template>
        </div>
      </div>

      <div
        v-if="selectedConnections.length > 0"
        class="selection-action-bar"
        role="region"
        :aria-label="t('connections.selectedHostsCount', { count: selectedConnections.length })"
      >
        <strong class="selection-count">{{ t('connections.selectedHostsCount', { count: selectedConnections.length }) }}</strong>
        <div class="selection-chips">
          <button
            v-for="host in selectedConnections"
            :key="host.id"
            type="button"
            class="selection-chip"
            :title="t('ai.workspace.removeSelected', { name: host.name })"
            :aria-label="t('ai.workspace.removeSelected', { name: host.name })"
            @click="removeSelectedConnection(host.id)"
          >
            <span
              class="selection-bar-dot"
              :style="hasConnectionColorTag(host.colorTag) ? { background: getConnectionTagColor(host.colorTag) } : undefined"
              aria-hidden="true"
            />
            <span>{{ host.name }}</span>
            <AppIcon name="close" size="xs" />
          </button>
        </div>
        <div class="selection-bar-actions">
          <button type="button" class="ui-btn ui-btn-ghost ui-btn-sm clear-connection-selection" @click="clearSelection">
            {{ t('connections.clearSelection') }}
          </button>
          <button
            type="button"
            class="ui-btn ui-btn-primary ui-btn-sm"
            @click="openAiChatForConnections(selectedConnections)"
          >
            <AppIcon name="ai-chat" size="sm" />
            <span>{{ selectedConnections.length > 1 ? t('connections.aiStartSelected', { count: selectedConnections.length }) : t('connections.aiChat') }}</span>
          </button>
        </div>
      </div>
    </div>

    <ConnectionsAiWorkspace
      v-if="aiWorkspaceMounted"
      v-show="showStandaloneAi"
      ref="aiWorkspaceRef"
      :active="active && showStandaloneAi"
      :open="aiWorkspaceOpen"
      :refresh-token="aiWorkspaceRefreshToken"
      :terminal-panel="aiTerminalPanel"
      @close="returnToConnections"
      @connect="onConnectFromRow"
      @show-terminal="emit('show-ai-terminal', $event)"
      @show-ai-only="emit('show-ai-only')"
    />

    <AiKnowledgeGroupDialog v-if="KNOWLEDGE_GROUPS_ENABLED && showKnowledgeGroup && active" :initial-ids="knowledgeSelection" @close="showKnowledgeGroup = false" @saved="knowledgeGroupSaved" />
    <AiKnowledgeGroupEditor v-if="KNOWLEDGE_GROUPS_ENABLED && knowledgeGroupId && active" :group-id="knowledgeGroupId" :active="active" @close="knowledgeGroupId = undefined" />
    <CredentialManagerModal v-if="showCredentialManager" v-model="showCredentialManager" />

    <ConnectionForm
      v-if="showForm"
      :connection="editingConnection"
      :default-group-id="activeGroupId || undefined"
      @saved="onFormSaved"
      @cancel="onFormCancel"
      @open-settings="(tab) => emit('open-settings', tab)"
    />
  </div>
</template>

<style scoped>
.connections-page {
  position: relative;
  flex: 1;
  display: flex;
  min-height: 0;
  min-width: 0;
  overflow: hidden;
}

.connections-main {
  flex: 1;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  padding: 18px 22px 20px;
  min-width: 0;
  min-height: 0;
}

/* Keep bulk actions visible while the connection list scrolls. */
.selection-action-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 12px;
  flex-shrink: 0;
  margin-top: 10px;
  padding: 8px 12px;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  background: var(--bg-secondary);
}

.selection-count {
  flex-shrink: 0;
  color: var(--text-primary);
  font-size: var(--font-ui-sm);
}

.selection-chips {
  display: flex;
  flex: 1 1 80px;
  flex-wrap: wrap;
  gap: 5px;
  min-width: 0;
  max-height: 58px;
  overflow: auto;
}

.selection-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  max-width: 170px;
  padding: 3px 7px;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  background: var(--bg-primary);
  color: var(--text-secondary);
  font: inherit;
  font-size: var(--font-caption);
  cursor: pointer;
}

.selection-chip > span:not(.selection-bar-dot) {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.selection-chip:hover {
  color: var(--text-primary);
  border-color: var(--accent);
}

.selection-bar-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--accent);
}

.selection-bar-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  max-width: 100%;
  margin-inline-start: auto;
  flex-shrink: 0;
}

.filter-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  min-width: 0;
  max-width: 100%;
}

.cross-group-hint {
  flex-shrink: 0;
  align-self: flex-start;
  margin: 0 0 8px;
}

.cross-group-hint-inline {
  margin: 0 0 6px;
  font-size: var(--font-ui-sm);
}

.color-filter {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  min-width: 0;
}

.sort-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.active-tag {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 4px 2px 8px;
  border-radius: 999px;
  border: 1px solid var(--border-color);
  background: var(--tab-selected-surface);
  box-shadow: var(--tab-selected-shadow);
  color: var(--text-primary);
  font-size: var(--font-caption);
}
/* Sits inside the 22px pill; keep the round hit target. */
.active-tag-clear { --icon-btn-sm: calc(22px * var(--ui-scale)); border-radius: 50%; }
.tag-filter :deep(.dropdown-trigger) { min-height: 30px; padding: 3px 10px; font-size: var(--font-ui-sm); }
.sort-control :deep(.dropdown-trigger) { min-height: 30px; padding: 3px 10px; font-size: var(--font-ui-sm); }

.tag-filter-swatch {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex-shrink: 0;
}

.list-keyboard-hint {
  flex-shrink: 0;
  margin: 0 0 4px;
  color: var(--text-secondary);
  font-size: var(--font-caption);
  line-height: 1.4;
}

.connections-page :deep(:is(.ui-btn, .ui-icon-btn):hover) {
  transition-duration: 0s;
}

.connections-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-anchor: none;
  padding-right: 4px;
  /* Room for insertion line above first row + last-row descenders */
  padding-top: 6px;
  padding-bottom: 8px;
}

.density-switch { flex-shrink: 0; }

.knowledge-selectable { padding-left: 28px; }
.connection-knowledge-checkbox { position: absolute; left: 4px; top: 50%; transform: translateY(-50%); }
.connection-row-wrap {
  position: relative;
}

/*
 * Insertion indicator: full-width accent line + end caps (VS Code / Finder style).
 * Positioned in the gap above the target row.
 */
.connection-row-wrap.drop-before::before {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  top: -2px;
  height: 2px;
  background: var(--accent);
  border-radius: 1px;
  z-index: 3;
  pointer-events: none;
  box-shadow: 0 0 8px color-mix(in srgb, var(--accent) 55%, transparent);
}

/* Left / right circular caps on the insertion line */
.connection-row-wrap.drop-before::after {
  content: '';
  position: absolute;
  left: -1px;
  right: -1px;
  top: -5px;
  height: 8px;
  z-index: 4;
  pointer-events: none;
  background:
    radial-gradient(circle at 3px 50%, var(--accent) 0 3px, transparent 3.5px),
    radial-gradient(circle at calc(100% - 3px) 50%, var(--accent) 0 3px, transparent 3.5px);
}

/* First row: line sits just above the row (list has padding-top) */
.connection-row-wrap[data-conn-index='0'].drop-before::before {
  top: -2px;
}

.connection-row-wrap[data-conn-index='0'].drop-before::after {
  top: -5px;
}

.connection-row-wrap.drop-tail {
  height: 14px;
}

.connection-row-wrap.drop-tail.drop-before::before {
  top: 4px;
}

.connection-row-wrap.drop-tail.drop-before::after {
  top: 1px;
}

.empty-connections {
  border: 1px dashed var(--border-color);
  border-radius: 12px;
  background: transparent;
  margin-top: 8px;
}
</style>
