<script setup lang="ts">
import { computed, defineAsyncComponent, inject, nextTick, onBeforeUnmount, provide, reactive, ref, watch } from 'vue'
import SynchronizedInputBar from '@/components/terminal/SynchronizedInputBar.vue'
import { createSynchronizedInput, synchronizedInputKey } from '@/composables/terminal/useSynchronizedInput'
import { useI18n } from 'vue-i18n'
import WorkspaceDock from '@/components/workspace/WorkspaceDock.vue'
import AppIcon from '@/components/icons/AppIcon.vue'
import { WORKSPACE_TOOLS, type SshWorkspaceLayout, type WorkspaceTool } from '@shared/workspaceLayout'
const synchronizedInput = inject(synchronizedInputKey, null) ?? createSynchronizedInput()
provide(synchronizedInputKey, synchronizedInput)
import { syncAiTerminals } from '@/composables/ai/useAiChat'
import { useAiBackgroundJobs } from '@/composables/ai/useAiBackgroundJobs'
import TerminalWorkspace from '@/components/terminal/TerminalWorkspace.vue'
import type { Connection } from '@/env.d'
import type {
  ConnectionGroup,
  Session,
  SplitDropPayload,
  SplitPaneAddPayload,
  SplitPaneSessionPayload,
  SplitPreviewPayload,
  SplitSwapPayload,
} from '@/domain/session/types'
import type { SplitMode, SplitSide, TerminalAiSnapshot } from '@/domain/terminal/types'
import type { BatchCommandTarget } from '@/domain/snippets/types'
import { getSnippetContext, getTerminalLabel } from '@/utils/session/sessionDisplay'
import { globalActiveTransfers } from '@/composables/sftp/useTransfers'
import { scheduleAfterTerminalVisible } from '@/utils/terminal/workspaceTerminalFocus'

onBeforeUnmount(() => {
  cancelPendingTerminalFocus?.()
  cancelPendingTerminalFocus = null
  synchronizedInput.stop()
})

const FileSidebar = defineAsyncComponent(() => import('@/components/sftp/FileSidebar.vue'))
const MonitorPanel = defineAsyncComponent(() => import('@/components/monitor/MonitorPanel.vue'))
const AiSidebar = defineAsyncComponent(() => import('@/components/ai/AiSidebar.vue'))
const BatchCommandPanel = defineAsyncComponent(() => import('@/components/snippets/BatchCommandPanel.vue'))
const CommandSnippetsPanel = defineAsyncComponent(() => import('@/components/snippets/CommandSnippetsPanel.vue'))
const CommandSnippetPalette = defineAsyncComponent(() => import('@/components/snippets/CommandSnippetPalette.vue'))
const DockerWorkspace = defineAsyncComponent(() => import('@/components/docker/DockerWorkspace.vue'))

const props = withDefaults(defineProps<{
  active?: boolean
  layout: SshWorkspaceLayout
  layoutReady: boolean
  layoutError: boolean
  layoutSaving: boolean
  syncInputOpen: boolean
  activeGroup: ConnectionGroup | null
  activeSession: Session | null
  activeSessionId: string | null
  connections: Connection[]
  liveSessionIds: string[]
  /** All open sessions across host tabs — keep terminals mounted when switching hosts */
  allSessions: Session[]
  unreadSessions: Set<string>
  aiApprovalSessions?: Set<string>
  showAiUnread: boolean
  showAiApproval?: boolean

  aiSidebarVisible: boolean
  hasLinkedAiView?: boolean
  linkedAiSessionId?: string
  sidebarVisible: boolean
  sidebarSessionId: string | null
  aiSelectionRequest: {
    id: number
    sessionId: string
    text: string
    mode: 'send' | 'insert'
  } | null

  monitorVisible: boolean
  monitorEnabled?: boolean
  batchPanelVisible: boolean
  snippetsPanelVisible: boolean
  snippetPaletteVisible?: boolean
  snippetDraftCommand?: string
  batchSessions: BatchCommandTarget[]
  batchInitialCommand: string

  splitMode: SplitMode
  splitRatio: number
  isSplit: boolean
  isResizing: boolean
  previewMode: SplitMode
  previewActive: boolean
  previewSide: SplitSide | null
  previewSessionId: string | null
  dividerSize: number
  splitPrimarySessionId: string | null
  secondarySessionId: string | null
  secondarySide: SplitSide

  /** Docker sub-tab is selected (main pane shows Docker, not a PTY). */
  dockerMode?: boolean
  /** Docker sub-tab exists on the current host (selected or not). */
  dockerTabOpen?: boolean
  dockerButtonEnabled?: boolean
  disconnectedSessionIds?: Set<string>
}>(), { active: true, monitorEnabled: true })

const visibleAiSessionId = computed(() => props.hasLinkedAiView ? props.linkedAiSessionId ?? null : props.activeSessionId)
const { runningCount: aiBackgroundTaskCount, scheduledCount: aiScheduledTaskCount } = useAiBackgroundJobs(() =>
  props.hasLinkedAiView ? visibleAiSessionId.value : props.allSessions.filter(s => s.connectionId === props.activeSession?.connectionId).map(s => s.id),
)
watch(() => props.dockerMode, (active) => { if (active) synchronizedInput.stop() })

const emit = defineEmits<{
  (e: 'layout-change', layout: SshWorkspaceLayout): void
  (e: 'layout-retry'): void
  (e: 'single-panel-mode', single: boolean): void
  (e: 'toggle-sync'): void
  (e: 'close-sync'): void
  (e: 'jump-ai-approval', sessionId: string): void
  (e: 'toggle-ai'): void
  (e: 'toggle-files'): void
  (e: 'toggle-monitor'): void
  (e: 'toggle-batch'): void
  (e: 'toggle-snippets'): void
  (e: 'toggle-docker'): void
  (e: 'select-docker'): void
  (e: 'close-docker'): void
  (e: 'back-to-terminal'): void
  (e: 'close-ai'): void
  (e: 'close-files'): void
  (e: 'close-monitor'): void
  (e: 'close-batch'): void
  (e: 'close-snippets'): void
  (e: 'close-snippet-palette'): void
  (e: 'clear-snippet-draft'): void
  (e: 'save-as-snippet', command: string): void
  (e: 'ai-selection-consumed', id: number): void
  (e: 'bind-file-sidebar', el: unknown): void

  (e: 'select-session', sessionId: string): void
  (e: 'close-session', sessionId: string): void
  (e: 'rename-session', sessionId: string, label: string): void
  (e: 'add-session', connectionId: string): void
  (e: 'session-closed', sessionId: string): void
  (e: 'reconnect', sessionId: string): void
  (e: 'cd-command', sessionId: string, command: string): void
  (e: 'pwd-output', sessionId: string, pwd: string): void
  (e: 'ai-selection', text: string, mode: 'send' | 'insert'): void
  (e: 'new-ai-draft', snapshot: TerminalAiSnapshot): void
  (e: 'split-preview', payload: SplitPreviewPayload | null): void
  (e: 'split-commit', payload: SplitDropPayload): void
  (e: 'swap-split-panes', payload: SplitSwapPayload): void
  (e: 'close-split'): void
  (e: 'select-split'): void
  (e: 'toggle-horizontal'): void
  (e: 'toggle-vertical'): void
  (e: 'start-split-resize', event: MouseEvent, container: HTMLElement): void
  (e: 'reset-split-ratio'): void
  (e: 'set-secondary-session', sessionId: string): void
  (e: 'send-to-batch', command: string): void
  (e: 'clear-batch-initial'): void
  (e: 'bind-terminal-container', el: HTMLElement | null): void
  (e: 'select-split-pane-session', payload: SplitPaneSessionPayload): void
  (e: 'add-split-pane-session', payload: SplitPaneAddPayload): void
  (e: 'close-split-pane-session', payload: SplitPaneSessionPayload): void
}>()

const { t } = useI18n()

type WorkspacePane = 'ai' | 'sftp' | 'docker'

const workspaceCacheKeys = reactive<Record<WorkspacePane, string[]>>({
  ai: [],
  sftp: [],
  docker: [],
})
watch(() => props.allSessions.map(({ id, connectionId }) => ({ id, connectionId })), syncAiTerminals, { immediate: true })

const aiPanels = computed(() => workspaceCacheKeys.ai.flatMap(connectionId => {
  const session = props.activeSession?.connectionId === connectionId
    ? props.activeSession : props.allSessions.find(s => s.connectionId === connectionId)
  return session ? [{ connectionId, sessionId: session.id }] : []
}))
const aiFreshOpenTokens = reactive<Record<string, number>>({})
let aiFreshOpenCounter = 0
const dockerCacheSessionIds = reactive(new Map<string, string>())
const aiOnlySessions = reactive(new Set<string>())
const aiOnly = computed(() => !props.hasLinkedAiView && !props.dockerMode && props.aiSidebarVisible && !!props.activeSession && aiOnlySessions.has(props.activeSession.id))
const terminalVisible = computed(() => !props.dockerMode && !aiOnly.value)

function toggleTerminalVisibility(sessionId: string) {
  if (!aiOnlySessions.delete(sessionId)) aiOnlySessions.add(sessionId)
}

watch(() => props.aiSidebarVisible, visible => {
  if (!visible && props.activeSession) aiOnlySessions.delete(props.activeSession.id)
})

function rememberOpenedKey(list: string[], key: string): string[] {
  return list.includes(key) ? list : [...list, key]
}

function rememberWorkspace(feature: WorkspacePane, key: string | null | undefined) {
  if (!key) return
  workspaceCacheKeys[feature] = rememberOpenedKey(workspaceCacheKeys[feature], key)
}

watch(
  () => props.liveSessionIds,
  (liveIds) => {
    const live = new Set(liveIds)
    const liveConnections = new Set(props.allSessions.map((session) => session.connectionId))
    workspaceCacheKeys.sftp = workspaceCacheKeys.sftp.filter(key => live.has(key))
    workspaceCacheKeys.ai = workspaceCacheKeys.ai.filter(key => liveConnections.has(key))
    for (const key of Object.keys(aiFreshOpenTokens)) {
      if (!liveConnections.has(key)) delete aiFreshOpenTokens[key]
    }
    for (const id of aiOnlySessions) {
      if (!live.has(id)) aiOnlySessions.delete(id)
    }
    workspaceCacheKeys.docker = workspaceCacheKeys.docker.filter((key) => liveConnections.has(key))
    for (const key of [...dockerCacheSessionIds.keys()]) {
      if (!liveConnections.has(key)) dockerCacheSessionIds.delete(key)
    }
  },
)

watch(
  [() => props.aiSidebarVisible, () => props.activeSession?.connectionId, () => props.hasLinkedAiView],
  ([visible, connectionId, linked], [wasVisible, , wasLinked]) => {
    if (!visible || !connectionId || linked) return
    rememberWorkspace('ai', connectionId)
    // Track explicit panel opens for context-file status refresh. Opening the
    // panel resumes the session's current conversation, including after tab switches.
    if (!wasVisible || wasLinked) {
      aiFreshOpenTokens[connectionId] = ++aiFreshOpenCounter
    }
  },
  { immediate: true },
)

watch(
  [() => props.sidebarVisible, () => props.sidebarSessionId],
  ([visible, sessionId]) => {
    if (visible) rememberWorkspace('sftp', sessionId as string | null)
  },
  { immediate: true },
)

watch(
  [() => props.dockerTabOpen, () => props.activeGroup?.connectionId, () => props.activeSessionId],
  ([open, connectionId, sessionId]) => {
    if (open && connectionId && sessionId) {
      dockerCacheSessionIds.set(connectionId as string, sessionId as string)
      rememberWorkspace('docker', connectionId as string)
    }
  },
  { immediate: true },
)

function connectionNameForSession(sessionId: string): string {
  return props.allSessions.find((session) => session.id === sessionId)?.connectionName || ''
}

function connectionIdForSession(sessionId: string): string {
  return props.allSessions.find((session) => session.id === sessionId)?.connectionId || ''
}

function terminalLabelForSession(sessionId: string): string {
  return getTerminalLabel(props.allSessions.find((item) => item.id === sessionId))
}

function dockerSessionId(connectionId: string): string {
  return dockerCacheSessionIds.get(connectionId) || ''
}

const approvalHint = computed(() => {
  const set = props.aiApprovalSessions
  if (!set || set.size === 0) return null
  const hidden: string[] = []
  const currentAiId = visibleAiSessionId.value
  for (const id of set) {
    const current = id === currentAiId || (!props.hasLinkedAiView && connectionIdForSession(id) === props.activeSession?.connectionId)
    if (!(current && props.aiSidebarVisible)) hidden.push(current && currentAiId ? currentAiId : id)
  }
  if (!hidden.length) return null
  const sessionId = hidden[0]
  const session = props.allSessions.find((item) => item.id === sessionId)
  return {
    sessionId,
    current: sessionId === currentAiId || !session,
    name: session?.connectionName || '',
    extra: hidden.length - 1,
  }
})

const terminalWorkspaceRef = ref<{
  focusActiveTerminal: () => boolean
} | null>(null)

/** Any live PTY on this host can drive collection; metrics are per connection. */
const monitorExecSessionId = computed(() => {
  const group = props.activeGroup
  if (!group || group.sessions.length === 0) return ''
  if (group.activeSessionId && group.sessions.some((session) => session.id === group.activeSessionId)) {
    return group.activeSessionId
  }
  return group.sessions[0].id
})
/** Declared before onBeforeUnmount so unmount can cancel stale rAF focus. */
let cancelPendingTerminalFocus: (() => void) | null = null

/** Restore xterm focus once the terminal is visible again. */
watch(
  terminalVisible,
  async (visible) => {
    cancelPendingTerminalFocus?.()
    cancelPendingTerminalFocus = null
    if (!visible) return
    await nextTick()
    if (!terminalVisible.value) return
    cancelPendingTerminalFocus = scheduleAfterTerminalVisible(() => {
      cancelPendingTerminalFocus = null
      if (terminalVisible.value && workspaceRoot.value?.checkVisibility()) terminalWorkspaceRef.value?.focusActiveTerminal()
    })
  },
)

function onSelectTerminal(sessionId: string) {
  if (props.dockerMode) emit('back-to-terminal')
  emit('select-session', sessionId)
}

const availableTools = computed(() =>
  WORKSPACE_TOOLS.filter(id => id !== 'sync' && (id !== 'monitor' || props.monitorEnabled !== false)),
)
watch(
  () => props.isSplit,
  (split) => {
    if (!split) {
      synchronizedInput.stop()
      if (props.syncInputOpen) emit('close-sync')
    }
  },
)
const activeTools = computed(() => ({
  ai: !props.dockerMode && !!props.activeSession && props.aiSidebarVisible,
  files: !props.dockerMode && !!props.sidebarSessionId && props.sidebarVisible,
  monitor: !props.dockerMode && !!props.activeGroup?.sessions.length && props.monitorVisible && props.monitorEnabled !== false,
  batch: !props.dockerMode && props.batchPanelVisible && props.batchSessions.length > 0,
  snippets: !props.dockerMode && props.snippetsPanelVisible,
  sync: false,
}))
const toolbar = computed(() => ({
  aiActive: activeTools.value.ai, filesActive: activeTools.value.files, monitorActive: activeTools.value.monitor,
  monitorEnabled: props.monitorEnabled, batchActive: activeTools.value.batch, snippetsActive: activeTools.value.snippets,
  syncActive: synchronizedInput.enabled.value || props.syncInputOpen, showAiUnread: props.showAiUnread, showAiApproval: props.showAiApproval,
  backgroundTaskCount: aiBackgroundTaskCount.value, scheduledTaskCount: aiScheduledTaskCount.value, activeTransfers: globalActiveTransfers.value,
  dockerActive: !!props.dockerMode, dockerDisabled: !props.dockerButtonEnabled && !props.dockerTabOpen,
  sidePanelsDisabled: !!props.dockerMode,
}))
const workspaceRoot = ref<HTMLElement>()
watch(() => Object.values(activeTools.value).some(Boolean), async (visible, wasVisible) => {
  if (visible || !wasVisible || props.dockerMode || !props.activeSession) return
  if (!workspaceRoot.value?.contains(document.activeElement)) return
  await nextTick()
  if (!workspaceRoot.value?.checkVisibility()) return
  cancelPendingTerminalFocus?.()
  cancelPendingTerminalFocus = scheduleAfterTerminalVisible(() => {
    cancelPendingTerminalFocus = null
    if (workspaceRoot.value?.checkVisibility() && !props.dockerMode && !Object.values(activeTools.value).some(Boolean)) terminalWorkspaceRef.value?.focusActiveTerminal()
  })
})
const opened = reactive({ batch: false, snippets: false })
watch(() => props.batchPanelVisible, visible => { if (visible) opened.batch = true }, { immediate: true })
watch(() => props.snippetsPanelVisible, visible => { if (visible) opened.snippets = true }, { immediate: true })
function toggleTool(id: WorkspaceTool) {
  switch (id) {
    case 'ai': emit('toggle-ai'); break
    case 'files': emit('toggle-files'); break
    case 'monitor': emit('toggle-monitor'); break
    case 'batch': emit('toggle-batch'); break
    case 'sync': {
      if (!props.syncInputOpen && !synchronizedInput.enabled.value) {
        const primaryId = props.splitPrimarySessionId || props.activeSessionId
        const pair = [primaryId, props.secondarySessionId].filter((id): id is string => !!id && synchronizedInput.available(id))
        const writable = pair.length >= 2 ? pair : props.batchSessions.map(s => s.id).filter(id => synchronizedInput.available(id))
        if (synchronizedInput.targets.value.length < 2 && writable.length >= 2) {
          synchronizedInput.select(writable)
        }
        synchronizedInput.start()
        void nextTick(() => terminalWorkspaceRef.value?.focusActiveTerminal())
      } else if (props.syncInputOpen && synchronizedInput.enabled.value) {
        synchronizedInput.stop()
      }
      emit('toggle-sync')
      break
    }
    case 'snippets': emit('toggle-snippets'); break
    case 'docker': emit('toggle-docker'); break
  }
}
</script>

<template>
  <div ref="workspaceRoot" class="workspace-content">
    <WorkspaceDock :layout="layout" :ready="layoutReady" :error="layoutError" :saving="layoutSaving" :active="activeTools" :available="availableTools" :toolbar="toolbar" :split-mode="isSplit ? splitMode : 'none'" :focused-panel="aiOnly ? 'ai' : undefined" :ai-alongside-terminal="hasLinkedAiView"
      @toggle="toggleTool" @change="emit('layout-change', $event)" @retry="emit('layout-retry')" @single-panel-mode="emit('single-panel-mode', $event)">
      <template #center>
        <div class="workspace-main">
          <SynchronizedInputBar v-if="!dockerMode" :sessions="batchSessions" :open="syncInputOpen" @close="emit('close-sync')" />
      <div v-if="approvalHint" class="ai-approval-bar">
        <span class="ai-approval-bar-text">
          {{
            approvalHint.current
              ? t('ai.approvalHintCurrent')
              : t('ai.approvalHintNamed', { name: approvalHint.name })
          }}
          <template v-if="approvalHint.extra">{{ t('ai.approvalHintMore', { n: approvalHint.extra }) }}</template>
        </span>
        <button type="button" class="ai-approval-bar-btn ui-btn ui-btn-xs ui-btn-primary" @click="emit('jump-ai-approval', approvalHint.sessionId)">
          {{ t('ai.approvalHintAction') }}
        </button>
      </div>
      <div class="terminal-host">
        <TerminalWorkspace
          ref="terminalWorkspaceRef"
          :active-group="activeGroup"
          :active-session="activeSession"
          :connections="connections"
          :all-sessions="allSessions"
          :live-session-ids="liveSessionIds"
          :unread-sessions="unreadSessions"
          :ai-approval-sessions="aiApprovalSessions"
          :split-mode="splitMode"
          :split-ratio="splitRatio"
          :is-split="isSplit"
          :is-resizing="isResizing"
          :preview-mode="previewMode"
          :preview-active="previewActive"
          :preview-side="previewSide"
          :preview-session-id="previewSessionId"
          :divider-size="dividerSize"
          :split-primary-session-id="splitPrimarySessionId"
          :secondary-session-id="secondarySessionId"
          :secondary-side="secondarySide"
          :workspace-visible="terminalVisible"
          :disconnected-session-ids="disconnectedSessionIds"
          :docker-tab-open="!!dockerTabOpen"
          :docker-tab-active="!!dockerMode"
          :sync-active="synchronizedInput.enabled.value || syncInputOpen"
          @select-session="onSelectTerminal"
          @toggle-sync="toggleTool('sync')"
          @close-session="emit('close-session', $event)"
          @rename-session="(id, label) => emit('rename-session', id, label)"
          @add-session="emit('add-session', $event)"
          @session-closed="emit('session-closed', $event)"
          @reconnect="emit('reconnect', $event)"
          @cd-command="(sid, cmd) => emit('cd-command', sid, cmd)"
          @pwd-output="(sid, pwd) => emit('pwd-output', sid, pwd)"
          @ai-selection="(text, mode) => emit('ai-selection', text, mode)"
          @new-ai-draft="emit('new-ai-draft', $event)"
          @save-as-snippet="(cmd) => emit('save-as-snippet', cmd)"
          @split-preview="emit('split-preview', $event)"
          @split-commit="emit('split-commit', $event)"
          @swap-split-panes="emit('swap-split-panes', $event)"
          @close-split="emit('close-split')"
          @select-split="emit('select-split')"
          @toggle-horizontal="emit('toggle-horizontal')"
          @toggle-vertical="emit('toggle-vertical')"
          @start-split-resize="(e, el) => emit('start-split-resize', e, el)"
          @reset-split-ratio="emit('reset-split-ratio')"
          @set-secondary-session="emit('set-secondary-session', $event)"
          @bind-terminal-container="emit('bind-terminal-container', $event)"
          @select-split-pane-session="emit('select-split-pane-session', $event)"
          @add-split-pane-session="emit('add-split-pane-session', $event)"
          @close-split-pane-session="emit('close-split-pane-session', $event)"
          @select-docker="emit('select-docker')"
          @close-docker="emit('close-docker')"
        >
          <template #docker-pane>
            <template v-for="connectionId in workspaceCacheKeys.docker" :key="connectionId">
              <DockerWorkspace
                v-if="dockerSessionId(connectionId)"
                v-show="dockerTabOpen && activeGroup?.connectionId === connectionId"
                :session-id="dockerSessionId(connectionId)"
                :ssh-disconnected="disconnectedSessionIds?.has(dockerSessionId(connectionId)) === true"
                @back-to-terminal="emit('back-to-terminal')"
                @reconnect="emit('reconnect', dockerSessionId(connectionId))"
              />
            </template>
          </template>
        </TerminalWorkspace>
      </div>

        </div>
      </template>
      <template #ai>
      <div v-show="hasLinkedAiView" class="ssh-linked-ai">
        <slot name="linked-ai" />
      </div>
      <AiSidebar
        v-for="{ connectionId, sessionId } in aiPanels"
        v-show="!hasLinkedAiView && activeSession?.id === sessionId"
        :key="connectionId"
        :session-id="sessionId"
        :terminal-session-id="disconnectedSessionIds?.has(sessionId) ? null : sessionId"
        :active="!hasLinkedAiView && activeSession?.id === sessionId && activeTools.ai"
        :task-float-target="workspaceRoot"
        :task-float-active="active && !hasLinkedAiView && !dockerMode && activeSession?.id === sessionId"
        :open-generation="aiFreshOpenTokens[connectionId] || 0"
        :selection-request="activeSession?.id === sessionId ? aiSelectionRequest : null"
        :class="{ 'ssh-split-ai': isSplit }"
        @close="emit('close-ai')"
        @selection-consumed="emit('ai-selection-consumed', $event)"
      >
        <template #header-leading>
          <button
            type="button"
            class="ssh-ai-terminal-toggle"
            :class="aiOnly ? 'ui-btn ui-btn-sm' : 'ui-icon-btn ui-icon-btn-sm'"
            :title="t(aiOnly ? 'toolbar.showTerminal' : 'toolbar.showOnlyAi')"
            :aria-label="t(aiOnly ? 'toolbar.showTerminal' : 'toolbar.showOnlyAi')"
            @click="toggleTerminalVisibility(sessionId)"
          >
            <AppIcon :name="aiOnly ? 'terminal' : 'maximize'" size="sm" />
            <span v-if="aiOnly">{{ t('toolbar.showTerminal') }}</span>
          </button>
        </template>
        <template v-if="isSplit" #header-trailing>
          <div class="ssh-ai-target" :title="t('toolbar.aiSplitTargetHint')">
            {{ t('toolbar.aiSplitTarget', { name: connectionNameForSession(sessionId), terminal: terminalLabelForSession(sessionId) }) }}
          </div>
        </template>
      </AiSidebar>
      </template>
      <template #files>
      <FileSidebar
        v-for="sessionId in workspaceCacheKeys.sftp"
        v-show="sidebarSessionId === sessionId"
        :key="sessionId"
        :ref="(el) => { if (sidebarSessionId === sessionId) emit('bind-file-sidebar', el) }"
        :session-id="sessionId"
        :connection-id="connectionIdForSession(sessionId)"
        :connection-name="connectionNameForSession(sessionId)"
        :terminal-label="terminalLabelForSession(sessionId)"
        @close="emit('close-files')" />
      </template>
      <template #monitor>
        <MonitorPanel v-if="activeTools.monitor && activeGroup" :key="activeGroup.connectionId"
          :session-id="monitorExecSessionId" :connection-id="activeGroup.connectionId" :connection-name="activeGroup.connectionName"
          @close="emit('close-monitor')" />
      </template>
      <template #batch>
        <template v-if="opened.batch">
        <BatchCommandPanel
          :sessions="batchSessions"
          :initial-command="batchInitialCommand"
          @close="emit('close-batch')"
          @clear-initial="emit('clear-batch-initial')"
          @save-as-snippet="emit('save-as-snippet', $event)" />
        </template>
      </template>
      <template #snippets>
        <template v-if="opened.snippets">
        <CommandSnippetsPanel
          :session-id="activeSessionId"
          :snippet-context="activeSession ? getSnippetContext(connections, activeSession.connectionId) : null"
          :sessions="batchSessions.map((s) => ({
            id: s.id,
            label: s.displayName || s.terminalLabel || s.id,
            host: s.host,
            user: s.user,
            port: s.port,
            name: s.connectionName,
          }))"
          :draft-command="snippetDraftCommand"
          @close="emit('close-snippets')"
          @send-to-batch="emit('send-to-batch', $event)"
          @clear-draft="emit('clear-snippet-draft')" />
        </template>
      </template>
    </WorkspaceDock>
    <CommandSnippetPalette
      :visible="!!snippetPaletteVisible"
      :session-id="activeSessionId"
      :snippet-context="activeSession ? getSnippetContext(connections, activeSession.connectionId) : null"
      :sessions="batchSessions.map((s) => ({
        id: s.id,
        label: s.displayName || s.terminalLabel || s.id,
        host: s.host,
        user: s.user,
        port: s.port,
        name: s.connectionName,
      }))"
      @close="emit('close-snippet-palette')"
    />

  </div>
</template>

<style scoped>
.workspace-content {
  position: relative;
  flex: 1;
  display: flex;
  overflow: hidden;
  min-width: 0;
}

.ssh-split-ai :deep(.ai-header) { flex-wrap: wrap; }
.ssh-linked-ai, .ssh-linked-ai :deep(.ssh-linked-ai-host) { display: flex; flex: 1; min-width: 0; min-height: 0; }
.ssh-ai-terminal-toggle { flex-shrink: 0; white-space: nowrap; }
@container ai-sidebar (max-width: 320px) {
  .ssh-ai-terminal-toggle span { display: none; }
}
.ssh-ai-target { flex: 0 0 100%; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-secondary); font-size: var(--font-caption); }

.workspace-main {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.ai-approval-bar {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 12px;
  background: color-mix(in srgb, var(--warning) 16%, var(--bg-secondary));
  border-bottom: 1px solid color-mix(in srgb, var(--warning) 40%, var(--border-color));
  color: var(--text-primary);
  font-size: var(--font-ui-sm);
}

.ai-approval-bar-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.ai-approval-bar-btn {
  flex-shrink: 0;
}

.terminal-host {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  overflow: hidden;
}

/* Cached Docker workspace host — fill remaining width like terminal */
.workspace-main > :deep(.docker-workspace) {
  flex: 1;
  min-width: 0;
  min-height: 0;
}

</style>
