<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, onMounted, onBeforeUnmount, provide, ref, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import ConnectionsView from './views/ConnectionsView.vue'
import TabBar from '@/components/app/TabBar.vue'
import AppTitlebar from '@/components/app/AppTitlebar.vue'
import AppWorkspaceShell from '@/components/app/AppWorkspaceShell.vue'
import { applyAppSettings } from '@/composables/settings/applyAppSettings'
import { applyUiSizes } from '@/composables/app/useUiDensity'
import AppDialogHost from '@/components/app/AppDialogHost.vue'
import UploadConflictDialog from '@/components/sftp/UploadConflictDialog.vue'
import { measureRendererModule, measureRendererLayout, recordRendererTiming } from '@/composables/app/rendererPerformance'
import { createSynchronizedInput, synchronizedInputKey } from '@/composables/terminal/useSynchronizedInput'

const SettingsView = defineAsyncComponent(() => measureRendererModule('settings-load', () => import('./views/SettingsView.vue')))
const DatabaseView = defineAsyncComponent(() => measureRendererModule('database-load', () => import('./views/DatabaseView.vue')))
const McpView = defineAsyncComponent(() => import('./views/McpView.vue'))
const SshWorkspace = defineAsyncComponent(() => measureRendererModule('ssh-load', () => import('@/components/workspace/SshWorkspace.vue')))
const HostKeyMismatchDialog = defineAsyncComponent(() => import('@/components/common/HostKeyMismatchDialog.vue'))
const DecryptionFailedDialog = defineAsyncComponent(() => import('@/components/app/DecryptionFailedDialog.vue'))
const KeyboardInteractiveDialog = defineAsyncComponent(() => import('@/components/app/KeyboardInteractiveDialog.vue'))
const OnboardingTips = defineAsyncComponent(() => import('@/components/app/OnboardingTips.vue'))
const GlobalJumpPalette = defineAsyncComponent(() => import('@/components/app/GlobalJumpPalette.vue'))
const ShortcutsHelpOverlay = defineAsyncComponent(() => import('@/components/app/ShortcutsHelpOverlay.vue'))
import type { AppBootstrapData } from './env.d'
import type { AppSettingsAll } from '@shared/types/settings'
import { ElMessage } from 'element-plus/es/components/message/index'
import { useTheme } from '@/composables/app/useTheme'
import {
  sanitizeFancyCursorStyle,
  useFancyCursor,
  type FancyCursorStyle,
} from '@/composables/app/useFancyCursor'
import {
  applyAppBackground,
  sanitizeAppBackgroundFit,
  clampBackgroundOverlay,
} from '@/composables/app/useAppBackground'
import { useTerminalPwd } from './composables/terminal/useTerminalPwd'
import type { TerminalAiSnapshot } from '@/domain/terminal/types'
import { useSessionManager, HOME_ID } from './composables/session/useSessionManager'
import { useSidebarState } from '@/composables/workspace/useSidebarState'
import { useLatencyState } from './composables/session/useLatencyState'
import { useAppKeyboard } from '@/composables/app/useAppKeyboard'
import { useSplitTerminal } from './composables/terminal/useSplitTerminal'
import { useWorkspaceSplitController } from './composables/terminal/useWorkspaceSplitController'
import { useAiReplyBadge } from './composables/ai/useAiReplyBadge'
import { useAiApprovalHint } from './composables/ai/useAiApprovalHint'
import { aiTerminalIds } from './composables/ai/useAiChat'
import { onAiReplyComplete } from './composables/ai/aiReplyEvents'
import { useSecurityDialogs } from '@/composables/app/useSecurityDialogs'
import { useAppNavigation } from '@/composables/app/useAppNavigation'
import { useAppWindowRouting } from '@/composables/app/useAppWindowRouting'
import { useWorkspacePanels } from '@/composables/workspace/useWorkspacePanels'
import { useWorkspaceLayout } from '@/composables/workspace/useWorkspaceLayout'
import { useWorkspacePanelPolicy } from '@/composables/workspace/useWorkspacePanelPolicy'
import { useAiTerminalLink } from '@/composables/workspace/useAiTerminalLink'
import { workspacePanelEdge, type WorkspacePanel } from '@shared/workspaceLayout'
import { useDockerWorkspaceMode } from './composables/docker/useDockerWorkspaceMode'
import { useSessionActions } from './composables/session/useSessionActions'
import { getTerminalLabel } from './utils/session/sessionDisplay'
import { useSnippetHotkeys } from '@/composables/snippets/useSnippetHotkeys'
import { useDockerSshBridge } from '@/composables/docker/useDockerSshBridge'
import { useTransferToasts } from '@/composables/app/useTransferToasts'
import { useMcpBridge } from '@/composables/app/useMcpBridge'
import { addAppEventListener, emitAppEvent, removeAppEventListener, type AppEvent } from '@/utils/shared/appEvents'
import { sshSessionWarnLevel } from '@shared/appResourceStats'

const { t } = useI18n()
const { theme, customColors } = useTheme()
const fancyCursorEnabled = ref(false)
const fancyCursorStyle = ref<FancyCursorStyle>('ring')
useFancyCursor(fancyCursorEnabled, fancyCursorStyle)
const pwdTracker = useTerminalPwd({
  isDirectory: (sessionId, path) => window.LiteConnect.sftpExists(sessionId, path, true),
})

function onFancyCursorSettingsChange(e: AppEvent<'fancy-cursor-settings-change'>) {
  const detail = e.detail
  if (typeof detail?.enabled === 'boolean') {
    fancyCursorEnabled.value = detail.enabled
  }
  if (detail?.style != null) {
    fancyCursorStyle.value = sanitizeFancyCursorStyle(detail.style)
  }
}

async function loadFancyCursorSettings() {
  try {
    const [enabled, style] = await Promise.all([
      window.LiteConnect.getFancyCursorEnabled(),
      window.LiteConnect.getFancyCursorStyle(),
    ])
    fancyCursorEnabled.value = enabled === true
    fancyCursorStyle.value = sanitizeFancyCursorStyle(style)
  } catch {
    fancyCursorEnabled.value = false
    fancyCursorStyle.value = 'ring'
  }
}

async function loadAppBackgroundSettings() {
  try {
    const bg = await window.LiteConnect.getAppBackground()
    applyAppBackground({
      imageUrl: bg?.imageUrl || '',
      fit: sanitizeAppBackgroundFit(bg?.fit),
      overlay: clampBackgroundOverlay(bg?.overlay),
    })
  } catch {
    applyAppBackground({ imageUrl: '' })
  }
}

function onAppBackgroundSettingsChange(e: AppEvent<'app-background-settings-change'>) {
  const detail = e.detail
  applyAppBackground({
    imageUrl: detail?.imageUrl || detail?.dataUrl || '',
    fit: sanitizeAppBackgroundFit(detail?.fit),
    overlay: clampBackgroundOverlay(detail?.overlay),
  })
}

const session = useSessionManager({ pwdTracker })
const {
  groups,
  connections,
  recentConnections,
  connectingConnectionIds,
  connectionStages,
  connectionErrors,
  cancelConnection,
  activeGroupId,
  isHomeActive,
  activeGroup,
  activeSession,
  activeSessionId,
  onConnect,
  onCloseGroup,
  onSelectGroup,
  onSelectHome,
  onQuickConnect,
  onSelectSession,
  onCloseSession,
  renameSession,
  onSessionClosed,
  removeSessionFromState,
  createSession,
  adoptSession,
  hasOpenSession,
  syncConnectionName,
  getGroupBySessionId,
  getGroupByConnectionId,
  getLastSessionId,
  connectSidebar,
  loadConnections,
  loadRecentConnections,
  hydrateConnectionData,
  restoreWorkspaceTabs,
} = session

const standaloneAiSelected = ref(false)
function selectConnectionsHome() {
  standaloneAiSelected.value = false
  onSelectHome()
}

function selectStandaloneAi() {
  standaloneAiSelected.value = true
  onSelectHome()
}

const connectionsBootstrap = ref<Pick<AppBootstrapData, 'connections' | 'groups'> | null>(null)
const appSettingsSnapshot = shallowRef<AppSettingsAll>()
const bootstrapPending = ref(true)
const jumpPaletteVisible = ref(false)
const shortcutsHelpVisible = ref(false)
const terminalDropContainer = ref<HTMLElement | null>(null)

const workspaceLayout = useWorkspaceLayout()
const singleDockPanel = ref(false), syncInputOpen = ref(false)
const canShowAlongside = (a: WorkspacePanel, b: WorkspacePanel) => !singleDockPanel.value && workspacePanelEdge(workspaceLayout.layout.value, a) !== workspacePanelEdge(workspaceLayout.layout.value, b)
const sidebar = useSidebarState({
  canShowAlongside,
  groups,
  activeGroupId,
  activeSessionId,
  HOME_ID,
  getGroupByConnectionId,
  getLastSessionId,
})

const {
  sidebarVisible,
  aiSidebarVisible,
  monitorVisible,
  monitorEnabled,
  sidebarSessionId,
  sidebarGroupId,
  aiSelectionRequest,
  connectionsViewRef,
  fileSidebarRef,
  toggleSidebar,
  toggleAiSidebar,
  setSidebarTarget,
  syncSidebarState,
  handleAiSelection,
  handleAiSelectionConsumed,
  handleMonitorSettingsChange,
} = sidebar

connectSidebar({
  sidebarVisible,
  aiSidebarVisible,
  sidebarGroupId,
  sidebarSessionId,
  fileSidebarRef,
  setSidebarTarget,
  syncSidebarState,
})

const { unreadSessions, markUnread, clearUnread, hasUnread } = useAiReplyBadge()

const {
  latencyMap,
  latencyEnabled,
  latencyIntervalMs,
  handleLatencySettingsChange,
} = useLatencyState({ groups })

const {
  splitMode,
  splitRatio,
  isSplit,
  hasSplitGroup,
  isResizing,
  previewMode,
  previewActive,
  previewSide,
  previewSessionId,
  splitPrimarySessionId,
  secondarySessionId,
  secondarySide,
  toggleHorizontal,
  toggleVertical,
  setSplitMode,
  setSplitPrimarySessionId,
  setSecondarySessionId,
  setSplitPreview,
  syncSplitAvailability,
  startSplitResize,
  resetSplitRatio,
  closeSplit,
  suspendSplit,
  restoreSplit,
  DIVIDER_SIZE,
} = useSplitTerminal()

const {
  selectSplitPaneSession,
  createSplitPaneSession,
  closeSplitPaneSession,
} = useWorkspaceSplitController({
  isSplit,
  activeSessionId,
  primarySessionId: splitPrimarySessionId,
  secondarySessionId,
  getGroupBySessionId,
  createSession,
  closeSession: async (sessionId) => {
    clearUnread(sessionId)
    await onCloseSession(sessionId)
  },
  setSidebarTarget,
  setPrimarySessionId: setSplitPrimarySessionId,
  setSecondarySessionId,
  closeSplit,
  suspendSplit,
  restoreSplit,
})

watch(hasSplitGroup, (split, wasSplit) => {
  if (!split || wasSplit) return
  const boundSession = activeGroup.value?.sessions.find(
    (session) => session.id === sidebarSessionId.value,
  ) ?? activeGroup.value?.sessions.find(
    (session) => session.id === splitPrimarySessionId.value,
  )
  const terminal = boundSession
    ? getTerminalLabel(boundSession)
    : t('terminal.primaryTerminal')
  ElMessage.info({
    message: t('terminal.splitSftpFollowHint', { terminal }),
    duration: 5000,
    showClose: true,
  })
})

function getActiveSplitPair() {
  const group = activeGroup.value
  const primaryId = group?.activeSessionId ?? null
  const retainedSecondaryId = isSplit.value && groups.value.some((candidate) => candidate.sessions.some(
    (session) => session.id === secondarySessionId.value && session.id !== primaryId,
  ))
    ? secondarySessionId.value
    : null
  const sameHostSecondaryId = group?.sessions.find((session) => session.id !== primaryId)?.id ?? null
  const secondaryId = retainedSecondaryId ?? sameHostSecondaryId
  return primaryId && secondaryId ? { primaryId, secondaryId } : null
}

function toggleHorizontalForActive() {
  const pair = getActiveSplitPair()
  if (!pair) return
  toggleHorizontal(pair.primaryId, pair.secondaryId)
}

function toggleVerticalForActive() {
  const pair = getActiveSplitPair()
  if (!pair) return
  toggleVertical(pair.primaryId, pair.secondaryId)
}

function selectWorkspaceSession(sessionId: string) {
  if (
    isSplit.value &&
    sessionId === secondarySessionId.value &&
    splitPrimarySessionId.value
  ) {
    onSwapSplitPanes({
      primarySessionId: splitPrimarySessionId.value,
      secondarySessionId: sessionId,
    })
    return
  }
  if (
    isSplit.value &&
    sessionId !== splitPrimarySessionId.value &&
    sessionId !== secondarySessionId.value
  ) {
    suspendSplit()
  }
  const group = getGroupBySessionId(sessionId)
  if (!group) return
  if (activeGroupId.value !== group.connectionId) onSelectGroup(group.connectionId)
  group.activeSessionId = sessionId
  setSidebarTarget(group.connectionId, sessionId)
}

function selectSplitGroup() {
  const primaryId = splitPrimarySessionId.value
  const secondaryId = secondarySessionId.value
  const primaryGroup = primaryId ? getGroupBySessionId(primaryId) : null
  const secondaryGroup = secondaryId ? getGroupBySessionId(secondaryId) : null
  if (
    !primaryId ||
    !secondaryId ||
    !primaryGroup ||
    !secondaryGroup
  ) {
    closeSplit()
    return
  }
  if (activeGroupId.value !== primaryGroup.connectionId) onSelectGroup(primaryGroup.connectionId)
  primaryGroup.activeSessionId = primaryId
  setSidebarTarget(primaryGroup.connectionId, primaryId)
  restoreSplit()
}

function selectConnectionGroup(connectionId: string) {
  showSettingsPage.value = false
  appMode.value = 'ssh'
  const primaryId = splitPrimarySessionId.value
  const primaryGroup = primaryId ? getGroupBySessionId(primaryId) : null
  if (hasSplitGroup.value && primaryGroup?.connectionId === connectionId) {
    primaryGroup.activeSessionId = primaryId
    setSidebarTarget(connectionId, primaryId)
    restoreSplit()
  } else if (isSplit.value) {
    suspendSplit()
  }
  onSelectGroup(connectionId)
}

async function createStandaloneSession(connectionId: string) {
  const wasSplit = isSplit.value
  if (wasSplit) suspendSplit()
  const sessionId = await createSession(connectionId)
  if (!sessionId && wasSplit) restoreSplit()
}

const {
  showSettingsPage,
  settingsInitialTab,
  appMode,
  moduleSwitching,
  selectModule,
  requestModuleAction,
  databaseMounted,
  isMcpMode,
  sshWorkspaceMounted,
  settingsViewRef,
  isSshMode,
  isDatabaseMode,
  closeSettingsPage,
  openSettingsPage,
  enterDatabase,
  toggleSettingsPage,
  ensureSshWorkspaceMounted,
} = useAppNavigation({ onSelectHome: selectConnectionsHome })
const databaseTitlebar = shallowRef<HTMLElement | null>(null)

watch([appMode, showSettingsPage, isHomeActive], (_value, _previous, onCleanup) => {
  onCleanup(measureRendererLayout())
})

watch(isHomeActive, (home) => {
  if (!home) ensureSshWorkspaceMounted()
})

const {
  batchPanelVisible,
  snippetsPanelVisible,
  batchInitialCommand,
  snippetPaletteVisible,
  snippetDraftCommand,
  toggleBatchPanel,
  toggleSnippetsPanel,
  openSnippetsPanelWithDraft,
  clearSnippetDraftCommand,
  openSnippetPalette,
  closeSnippetPalette,
  toggleMonitorPanel,
  openBatchWithCommand,
  clearBatchInitialCommand,
} = useWorkspacePanels(monitorVisible, canShowAlongside)
useWorkspacePanelPolicy(workspaceLayout.layout, { ai: aiSidebarVisible, files: sidebarVisible, monitor: monitorVisible,
  batch: batchPanelVisible, snippets: snippetsPanelVisible, sync: syncInputOpen }, singleDockPanel)

const {
  isDockerMode,
  dockerButtonEnabled,
  toggleDockerWorkspace,
  enterDocker,
  enterTerminal,
  closeDockerTab,
  dockerTabOpen,
  applyModeForActiveSession,
  markSessionConnected,
  ensureSessionTracked,
  disconnectedSessionIds,
  forgetSession,
  pruneConnections,
} = useDockerWorkspaceMode({
  activeSessionId,
  activeConnectionId: computed(() => activeGroup.value?.connectionId ?? null),
  panels: {
    aiSidebarVisible,
    sidebarVisible,
    monitorVisible,
    batchPanelVisible,
    snippetsPanelVisible,
    snippetPaletteVisible,
  },
})

const aiTabActive = computed(() => isHomeActive.value && standaloneAiSelected.value && !!connectionsViewRef.value?.aiWorkspaceOpen)
const {
  linkedAiSessionId, linkedTerminalSessionId, hasDockedAi, hasLinkedAiView, workspaceAiSessionId, openingAiTerminal, showAiTerminal, showLinkedAiOnly, undockAi,
  deliverSelectionToLinkedAi, revealLinkedAiApproval, confirmHostKey: confirmLinkedHostKey, rejectHostKey: rejectLinkedHostKey,
} = useAiTerminalLink({
  activeConversation: () => connectionsViewRef.value?.activeAiConversation,
  isSshMode,
  isStandaloneAiActive: aiTabActive,
  isDockerMode,
  activeSessionId,
  aiSidebarVisible,
  disconnectedSessionIds,
  getGroup: getGroupByConnectionId,
  awaitingHostKey: connectionId => connectionStages.value[connectionId] === 'host-key',
  connectTerminal: connectionId => onConnect(connectionId, {
    activateWorkspace: false,
    preserveActiveSession: true,
    reuseWorkspaceConnection: true,
  }),
  adoptTerminalInBackground: (connectionId, sessionId) => adoptSession(connectionId, sessionId, { activateWorkspace: false, preserveActiveSession: true }),
  selectTerminal(sessionId) {
    standaloneAiSelected.value = false
    ensureSshWorkspaceMounted()
    selectWorkspaceSession(sessionId)
    if (isDockerMode.value) enterTerminal()
  },
  selectStandaloneAi,
  sendSelection: (conversation, text, mode) => connectionsViewRef.value?.sendTerminalSelection(conversation, text, mode) === true,
})
const aiTabVisible = computed(() => !!connectionsViewRef.value?.aiWorkspaceOpen && !hasDockedAi.value)

function openStandaloneAiTab() {
  undockAi()
  selectStandaloneAi()
}

function closeStandaloneAiTab() {
  standaloneAiSelected.value = false
  connectionsViewRef.value?.closeAiWorkspace()
}

async function navigateAiTab() {
  if (aiTabVisible.value) return requestModuleAction('ssh', openStandaloneAiTab)
}

const linkedAiHost = shallowRef<HTMLElement>()
const aiTerminalPanel = computed(() => ({
  host: hasLinkedAiView.value ? linkedAiHost.value : undefined,
  sessionId: linkedTerminalSessionId.value,
  visible: aiSidebarVisible.value,
  opening: openingAiTerminal.value,
}))

function guardedToggleSidebar() {
  if (isDockerMode.value) return
  toggleSidebar()
}
function guardedToggleAiSidebar() {
  if (isDockerMode.value) return
  toggleAiSidebar()
}
function guardedAiSelection(text: string, mode: 'send' | 'insert') {
  if (isDockerMode.value) return
  if (hasLinkedAiView.value) deliverSelectionToLinkedAi(text, mode)
  else handleAiSelection(text, mode)
}

function openAiDraftFromTerminal(snapshot: TerminalAiSnapshot) {
  if (!isSshMode.value || isDockerMode.value) return
  const source = getGroupBySessionId(snapshot.sessionId)?.sessions.find(session => session.id === snapshot.sessionId)
  if (!source || source.connectionId !== snapshot.connectionId) return
  connectionsViewRef.value?.openAiDraftFromTerminal({ ...snapshot, terminalLabel: getTerminalLabel(source) })
}

function bindFileSidebar(el: unknown) {
  fileSidebarRef.value = el
}

async function navigateSshHome() {
  return requestModuleAction('ssh', selectConnectionsHome)
}

async function navigateQuickConnect(connectionId: string) {
  return requestModuleAction('ssh', () => onQuickConnect(connectionId))
}

async function jumpToAiApproval(sessionId: string) {
  if (revealLinkedAiApproval(sessionId)) return
  if (connectionsViewRef.value?.hasAiConversation(sessionId)) {
    await requestModuleAction('ssh', () => {
      if (revealLinkedAiApproval(sessionId)) return
      connectionsViewRef.value?.revealAiConversation(sessionId)
    })
    return
  }
  const group = groups.value.find((g) => g.sessions.some((s) => s.id === sessionId))
  if (!group) return
  await requestModuleAction('ssh', () => {
    ensureSshWorkspaceMounted()
    if (isSplit.value) suspendSplit()
    if (activeGroupId.value !== group.connectionId) onSelectGroup(group.connectionId)
    if (activeSessionId.value !== sessionId) selectWorkspaceSession(sessionId)
    if (isDockerMode.value) enterTerminal()
    aiSidebarVisible.value = true
  })
}
function guardedToggleMonitorPanel() {
  if (isDockerMode.value || !monitorEnabled.value) return
  toggleMonitorPanel()
}
function guardedToggleBatchPanel() {
  if (isDockerMode.value) return
  toggleBatchPanel()
}
function guardedToggleSnippetsPanel() {
  if (isDockerMode.value) return
  toggleSnippetsPanel()
}

/** Open the Docker sub-tab under the current SSH host (同列于终端 1 / 终端 2). */
async function handleEnterDocker() {
  if (isDbWindow) return
  await requestModuleAction('ssh', () => {
    ensureSshWorkspaceMounted()
    if (isHomeActive.value || !dockerButtonEnabled.value) {
      ElMessage.warning(t('toolbar.dockerDisabled'))
      return
    }
    enterDocker()
  })
}

async function handleToggleDocker() {
  if (isDbWindow) return
  await requestModuleAction('ssh', () => {
    ensureSshWorkspaceMounted()
    if (isHomeActive.value || (!isDockerMode.value && !dockerButtonEnabled.value)) {
      ElMessage.warning(t('toolbar.dockerDisabled'))
      return
    }
    toggleDockerWorkspace()
  })
}

const {
  hostKeyMismatchVisible,
  hostKeyMismatchData,
  decryptionFailedVisible,
  decryptionFailedData,
  handleHostKeyAccept: confirmHostKey,
  handleHostKeyReject: rejectHostKey,
  handleDecryptionFailedGoEdit,
  handleDecryptionFailedDismiss,
  keyboardPrompt,
  handleKeyboardSubmit,
  handleKeyboardCancel,
} = useSecurityDialogs({
  connections,
  onSelectHome: navigateSshHome,
  editConnection: (conn) => requestModuleAction('ssh', async () => {
    selectConnectionsHome()
    await nextTick()
    connectionsViewRef.value?.editConnection?.(conn)
  }),
  adoptSession,
  hasOpenSession,
})

const handleHostKeyAccept = () => confirmLinkedHostKey(hostKeyMismatchData.value, confirmHostKey)

function handleHostKeyReject() {
  rejectLinkedHostKey(hostKeyMismatchData.value)
  rejectHostKey()
}

const { pendingApprovalSessions, hasPending: hasAiApprovalPending } = useAiApprovalHint()

const {
  batchSessions,
  liveSessionIds,
  handleSessionClosed,
  handleReconnect,
  handleCloseSession,
  onCdCommand,
  onPwdOutput,
  onDragSplitCommit,
  onSwapSplitPanes,
} = useSessionActions({
  groups,
  connections,
  activeGroup,
  pwdTracker,
  getGroupBySessionId,
  onSelectGroup,
  createSession,
  removeSessionFromState,
  onCloseSession,
  onSessionClosed,
  clearUnread,
  setSidebarTarget,
  setSplitPreview,
  setSplitPrimarySessionId,
  setSecondarySessionId,
  setSplitMode,
})

let lastSshWindowWarnLevel = 0
watch(liveSessionIds, (ids) => {
  const level = sshSessionWarnLevel(ids.length)
  if (level == null) {
    lastSshWindowWarnLevel = 0
    return
  }
  if (level <= lastSshWindowWarnLevel) return
  lastSshWindowWarnLevel = level
  ElMessage.warning({
    message: t('app.sshWindowMemoryHint', { n: ids.length }),
    duration: 8000,
    showClose: true,
  })
})

/** Flatten all open sessions so TerminalWorkspace can keep every xterm mounted. */
const allSessions = computed(() => {
  const list: import('./composables/session/useSessionManager').Session[] = []
  for (const g of groups.value) {
    for (const s of g.sessions) list.push(s)
  }
  return list
})

const { tryRunSnippetHotkey } = useSnippetHotkeys({
  activeSessionId,
  activeSession,
  connections,
  openSnippetPalette,
})

const { handleKeydown, handleWheel, handlePageZoomKeydown } = useAppKeyboard({
  isHomeActive,
  isSshWorkspace: isSshMode,
  activeGroup,
  toggleSidebar: guardedToggleSidebar,
  toggleAiSidebar: guardedToggleAiSidebar,
  toggleMonitor: guardedToggleMonitorPanel,
  toggleBatchPanel: guardedToggleBatchPanel,
  toggleSnippetsPanel: guardedToggleSnippetsPanel,
  toggleDocker: handleToggleDocker,
  openSnippetPalette,
  openJumpPalette: () => { jumpPaletteVisible.value = true },
  openShortcutsHelp: () => { shortcutsHelpVisible.value = true },
  onSnippetHotkey: (e) => tryRunSnippetHotkey(e),
  onAddSession: createSession,
  onSelectSession,
  hostKeyMismatchVisible,
  decryptionFailedVisible,
  onHostKeyReject: () => handleHostKeyReject(),
  onDecryptionDismiss: () => handleDecryptionFailedDismiss(),
})

let prevDockerSessionId: string | null = null
function trackSessionConnection(sessionId: string) {
  const sess = allSessions.value.find((s) => s.id === sessionId)
  ensureSessionTracked(sessionId, { connected: sess?.pending !== true })
}

watch(
  activeSessionId,
  (next) => {
    if (next) trackSessionConnection(next)
    applyModeForActiveSession(prevDockerSessionId, next)
    prevDockerSessionId = next
  },
  {
    immediate: true,
    // Apply the per-session snapshot before createSession/adoptSession performs
    // its intentional post-connect `sidebarVisible = true`. With the default
    // pre-flush timing this watcher ran later and hid the freshly opened SFTP.
    flush: 'sync',
  },
)

watch(
  allSessions,
  (sessions) => {
    for (const s of sessions) trackSessionConnection(s.id)
  },
  { immediate: true },
)

watch(
  () => groups.value.map((g) => g.connectionId),
  (ids) => {
    pruneConnections(ids)
  },
)

useDockerSshBridge({
  liveSessionIds,
  trackSessionConnection,
  markSessionConnected,
  forgetSession,
})

watch(liveSessionIds, (ids) => syncSplitAvailability(ids.length, ids))

provide('theme', theme)
provide('customColors', customColors)
provide('pwdTracker', pwdTracker)
provide(synchronizedInputKey, createSynchronizedInput())

let unsubReplyComplete: (() => void) | null = null
let unsubAiApprovalNotification: (() => void) | null = null
let unsubMonitorAlertClick: (() => void) | null = null
let unsubRuntimeSettings: (() => void) | null = null
let unsubSettingsChanged: (() => void) | null = null

watch(
  [workspaceAiSessionId, aiSidebarVisible],
  ([sid, aiVisible]) => {
    if (sid && aiVisible) aiTerminalIds(sid).forEach(clearUnread)
  },
  { immediate: true, flush: 'post' },
)

useTransferToasts()

useMcpBridge({
  enterSshWorkspace: async () => {
    if (!await requestModuleAction('ssh', () => ensureSshWorkspaceMounted())) return false
    ensureSshWorkspaceMounted()
    return true
  },
  createSession: connectionId => createSession(connectionId),
  closeSession: sessionId => handleCloseSession(sessionId),
  reloadConnections: () => loadConnections(),
})

const {
  launchParams,
  isDetachedWindow,
  isDbWindow,
  handleEnterDatabaseModule,
  handleEnterSshModule,
} = useAppWindowRouting({ appMode, enterDatabase, selectModule })

onMounted(async () => {
  let receivedUiSizes = false
  unsubSettingsChanged = window.LiteConnect.onSettingsChanged?.(({ settings, changed }) => {
    appSettingsSnapshot.value = settings
    if (changed.includes('uiDensity') || changed.includes('uiFontSize')) receivedUiSizes = true
    applyAppSettings(settings, changed)
  }) || null
  unsubRuntimeSettings = window.LiteConnect.onRuntimeSettingsChanged((settings) => {
    emitAppEvent('monitor-settings-change', { enabled: settings.monitorEnabled })
  })
  unsubMonitorAlertClick = window.LiteConnect.onMonitorAlertClick((connectionId) => {
    void requestModuleAction('ssh', () => {
      ensureSshWorkspaceMounted()
      if (groups.value.some(group => group.connectionId === connectionId)) {
        selectConnectionGroup(connectionId)
        monitorVisible.value = monitorEnabled.value
        return
      }
      void createSession(connectionId).then((sessionId) => {
        if (sessionId) monitorVisible.value = monitorEnabled.value
    })
    })
  })
  unsubAiApprovalNotification = window.LiteConnect.onAiApprovalNotificationClick((sessionId) => {
    jumpToAiApproval(sessionId)
  })
  unsubReplyComplete = onAiReplyComplete((sessionId) => {
    const ids = aiTerminalIds(sessionId)
    if (aiSidebarVisible.value && workspaceAiSessionId.value && ids.includes(workspaceAiSessionId.value)) return
    ids.forEach(markUnread)
  })
  document.addEventListener('keydown', handleKeydown)
  window.addEventListener('keydown', handlePageZoomKeydown, true)
  window.addEventListener('wheel', handleWheel, { passive: false, capture: true })
  addAppEventListener('latency-settings-change', handleLatencySettingsChange)
  addAppEventListener('monitor-settings-change', handleMonitorSettingsChange)
  addAppEventListener('fancy-cursor-settings-change', onFancyCursorSettingsChange)
  addAppEventListener('app-background-settings-change', onAppBackgroundSettingsChange)
  try {
    const bootstrap = await window.LiteConnect.getAppBootstrap()
    appSettingsSnapshot.value ??= bootstrap.settings
    if (appSettingsSnapshot.value) applyAppSettings(appSettingsSnapshot.value, ['theme', 'customColors'])
    if (!receivedUiSizes) applyUiSizes(bootstrap)
    hydrateConnectionData({
      connections: bootstrap.connections,
      recentConnections: bootstrap.recentConnections,
    })
    connectionsBootstrap.value = {
      connections: bootstrap.connections,
      groups: bootstrap.groups,
    }
    latencyEnabled.value = bootstrap.latencyEnabled
    latencyIntervalMs.value = bootstrap.latencyIntervalMs
    monitorEnabled.value = bootstrap.monitorEnabled
    fancyCursorEnabled.value = bootstrap.fancyCursorEnabled === true
    fancyCursorStyle.value = sanitizeFancyCursorStyle(bootstrap.fancyCursorStyle)
    applyAppBackground({
      imageUrl: bootstrap.appBackground?.imageUrl || '',
      fit: sanitizeAppBackgroundFit(bootstrap.appBackground?.fit),
      overlay: clampBackgroundOverlay(bootstrap.appBackground?.overlay),
    })

    if (!bootstrap.encryptionAvailable) {
      ElMessage.warning({
        message: t('app.bootstrapEncryptionWarn'),
        duration: 8000,
      })
    }

    if (!isDetachedWindow) {
      await restoreWorkspaceTabs()
    }

    bootstrapPending.value = false
    recordRendererTiming('bootstrap-ready', performance.now())

    if (isDetachedWindow && launchParams.connectionId) {
      // Auto-connect target host for detached workspace window
      const exists = bootstrap.connections.some((c) => c.id === launchParams.connectionId)
      if (exists) {
        void onConnect(launchParams.connectionId)
      } else {
        ElMessage.error(t('connections.openInNewWindowFailed'))
      }
    }
    return
  } catch (err) {
    console.error('[App Bootstrap]', err)
  }
  const encAvailable = await window.LiteConnect.isEncryptionAvailable()
  if (!encAvailable) {
    ElMessage.warning({
      message: t('app.bootstrapEncryptionWarn'),
      duration: 8000,
    })
  }
  latencyEnabled.value = await window.LiteConnect.getLatencyEnabled()
  latencyIntervalMs.value = await window.LiteConnect.getLatencyIntervalMs()
  monitorEnabled.value = await window.LiteConnect.getMonitorEnabled()
  await Promise.all([loadFancyCursorSettings(), loadAppBackgroundSettings()])
  await Promise.all([loadConnections(), loadRecentConnections()])
  if (!isDetachedWindow && !isDbWindow) {
    await restoreWorkspaceTabs()
  }
  bootstrapPending.value = false
  recordRendererTiming('bootstrap-ready', performance.now())
})

onBeforeUnmount(() => {
  unsubSettingsChanged?.()
  unsubRuntimeSettings?.()
  unsubMonitorAlertClick?.()
  unsubMonitorAlertClick = null
  unsubAiApprovalNotification?.()
  unsubAiApprovalNotification = null
  unsubReplyComplete?.()
  unsubReplyComplete = null
  document.removeEventListener('keydown', handleKeydown)
  window.removeEventListener('keydown', handlePageZoomKeydown, true)
  window.removeEventListener('wheel', handleWheel, { capture: true })
  removeAppEventListener('latency-settings-change', handleLatencySettingsChange)
  removeAppEventListener('monitor-settings-change', handleMonitorSettingsChange)
  removeAppEventListener('fancy-cursor-settings-change', onFancyCursorSettingsChange)
  removeAppEventListener('app-background-settings-change', onAppBackgroundSettingsChange)
})
</script>

<template>
  <div class="app-container">
    <!-- Wallpaper under all routes (connections / SSH / settings); toggled via html.has-app-bg -->
    <div class="app-bg-layer" aria-hidden="true"></div>

    <AppTitlebar
      :app-mode="appMode"
      :show-settings-page="showSettingsPage"
      :module-menu="isDetachedWindow || isDbWindow"
      :show-resources="appSettingsSnapshot?.titlebarResourcesVisible === true"
      :show-shortcuts="appSettingsSnapshot?.titlebarShortcutsVisible === true"
      @enter-ssh="handleEnterSshModule"
      @enter-database="handleEnterDatabaseModule"
      @enter-mcp="selectModule('mcp')"
      @toggle-settings="toggleSettingsPage"
      @open-shortcuts="shortcutsHelpVisible = true"
    >
      <template v-if="!showSettingsPage && appMode === 'ssh'" #tabs>
        <TabBar
          :groups="groups"
          :active-group-id="activeGroupId"
          :recent-connections="recentConnections"
          :connections="connections"
          :latency-map="latencyEnabled ? latencyMap : null"
          :latency-enabled="latencyEnabled"
          :unread-sessions="unreadSessions"
          :ai-approval-sessions="pendingApprovalSessions"
          :disconnected-session-ids="disconnectedSessionIds"
          :home-active="isHomeActive && !aiTabActive"
          :ai-tab-visible="aiTabVisible"
          :ai-tab-active="aiTabActive"
          :terminal-container="terminalDropContainer"
          :split-primary-session-id="splitPrimarySessionId"
          :split-secondary-session-id="secondarySessionId"
          :split-mode="splitMode"
          :split-group-active="isSplit"
          @select="selectConnectionGroup"
          @close="onCloseGroup"
          @select-home="navigateSshHome"
          @select-ai="navigateAiTab"
          @close-ai="closeStandaloneAiTab"
          @quick-connect="navigateQuickConnect"
          @split-preview="setSplitPreview"
          @split-commit="onDragSplitCommit"
          @select-split="selectSplitGroup"
          @close-split="closeSplit"
        />
      </template>
      <template #workspace>
        <div v-show="isDatabaseMode" ref="databaseTitlebar" class="database-titlebar-slot"></div>
      </template>
    </AppTitlebar>
    <AppWorkspaceShell :app-mode="appMode" :show-settings-page="showSettingsPage" :navigation-busy="moduleSwitching"
      :show-modules="!isDetachedWindow && !isDbWindow" @select-module="selectModule">

      <SettingsView
        v-if="showSettingsPage"
        ref="settingsViewRef"
        :initial-tab="settingsInitialTab"
        :initial-settings="appSettingsSnapshot"
        @settings-snapshot="appSettingsSnapshot = $event"
        @close="closeSettingsPage"
      />

      <div v-show="!showSettingsPage" class="app-main-body">
        <div v-show="isSshMode && isHomeActive" class="home-module">
          <ConnectionsView
            ref="connectionsViewRef"
            :active="isSshMode && isHomeActive && !showSettingsPage"
            :initial-data="connectionsBootstrap"
            :initial-data-pending="bootstrapPending"
            :connecting-connection-ids="connectingConnectionIds"
            :connection-stages="connectionStages"
            :connection-errors="connectionErrors"
            :ai-terminal-panel="aiTerminalPanel"
            :ai-tab-active="aiTabActive"
            @cancel-connect="cancelConnection"
            @connect="onConnect"
            @show-ai-terminal="showAiTerminal"
            @show-ai-only="showLinkedAiOnly"
            @select-ai-tab="openStandaloneAiTab"
            @select-connections="selectConnectionsHome"
            @connection-saved="syncConnectionName"
            @open-settings="openSettingsPage"
          />
        </div>

        <div v-show="isDatabaseMode" class="home-module">
          <DatabaseView
            v-if="databaseMounted"
            :titlebar-target="databaseTitlebar"
            :toolbar-visible="isDatabaseMode"
          />
        </div>
        <div v-if="isMcpMode" class="home-module">
          <McpView />
        </div>

        <SshWorkspace
          v-if="sshWorkspaceMounted"
          v-show="isSshMode && !isHomeActive"
          :active="isSshMode && !isHomeActive"
          :layout="workspaceLayout.layout.value"
          :layout-ready="workspaceLayout.ready.value"
          :layout-error="workspaceLayout.error.value"
          :layout-saving="workspaceLayout.saving.value"
          :sync-input-open="syncInputOpen"
          @layout-change="workspaceLayout.update"
          @layout-retry="workspaceLayout.retry"
          @single-panel-mode="singleDockPanel = $event"
          @toggle-sync="syncInputOpen = !syncInputOpen"
          @close-sync="syncInputOpen = false"
          :active-group="activeGroup"
          :active-session="activeSession"
          :active-session-id="activeSessionId"
          :connections="connections"
          :live-session-ids="liveSessionIds"
          :all-sessions="allSessions"
          :unread-sessions="unreadSessions"
          :ai-approval-sessions="pendingApprovalSessions"
          :show-ai-unread="!aiSidebarVisible && !!workspaceAiSessionId && aiTerminalIds(workspaceAiSessionId).some(hasUnread)"
          :show-ai-approval="!aiSidebarVisible && !!workspaceAiSessionId && aiTerminalIds(workspaceAiSessionId).some(hasAiApprovalPending)"
          :ai-sidebar-visible="aiSidebarVisible"
          :has-linked-ai-view="hasLinkedAiView"
          :linked-ai-session-id="linkedAiSessionId"
          :sidebar-visible="sidebarVisible"
          :sidebar-session-id="sidebarSessionId"
          :ai-selection-request="aiSelectionRequest"
          :monitor-visible="monitorVisible"
          :monitor-enabled="monitorEnabled"
          :batch-panel-visible="batchPanelVisible"
          :snippets-panel-visible="snippetsPanelVisible"
          :snippet-palette-visible="snippetPaletteVisible"
          :snippet-draft-command="snippetDraftCommand"
          :batch-sessions="batchSessions"
          :batch-initial-command="batchInitialCommand"
          :split-mode="splitMode"
          :split-ratio="splitRatio"
          :is-split="isSplit"
          :is-resizing="isResizing"
          :preview-mode="previewMode"
          :preview-active="previewActive"
          :preview-side="previewSide"
          :preview-session-id="previewSessionId"
          :divider-size="DIVIDER_SIZE"
          :split-primary-session-id="splitPrimarySessionId"
          :secondary-session-id="secondarySessionId"
          :secondary-side="secondarySide"
          :docker-mode="isDockerMode"
          :docker-tab-open="dockerTabOpen"
          :docker-button-enabled="dockerButtonEnabled"
          :disconnected-session-ids="disconnectedSessionIds"
          @jump-ai-approval="jumpToAiApproval"
          @toggle-ai="guardedToggleAiSidebar"
          @toggle-files="guardedToggleSidebar"
          @toggle-monitor="guardedToggleMonitorPanel"
          @toggle-batch="guardedToggleBatchPanel"
          @toggle-snippets="guardedToggleSnippetsPanel"
          @toggle-docker="toggleDockerWorkspace"
          @select-docker="enterDocker"
          @close-docker="closeDockerTab"
          @back-to-terminal="enterTerminal"
          @close-ai="aiSidebarVisible = false"
          @close-files="sidebarVisible = false"
          @close-monitor="monitorVisible = false"
          @close-batch="batchPanelVisible = false"
          @close-snippets="snippetsPanelVisible = false"
          @ai-selection-consumed="handleAiSelectionConsumed"
          @bind-file-sidebar="bindFileSidebar"
          @select-session="selectWorkspaceSession"
          @close-session="handleCloseSession"
          @rename-session="renameSession"
          @add-session="createStandaloneSession"
          @session-closed="handleSessionClosed"
          @reconnect="handleReconnect"
          @cd-command="onCdCommand"
          @pwd-output="onPwdOutput"
          @ai-selection="guardedAiSelection"
          @new-ai-draft="openAiDraftFromTerminal"
          @split-preview="setSplitPreview"
          @split-commit="onDragSplitCommit"
          @swap-split-panes="onSwapSplitPanes"
          @close-split="closeSplit"
          @select-split="selectSplitGroup"
          @toggle-horizontal="toggleHorizontalForActive"
          @toggle-vertical="toggleVerticalForActive"
          @start-split-resize="startSplitResize"
          @reset-split-ratio="resetSplitRatio"
          @set-secondary-session="setSecondarySessionId"
          @bind-terminal-container="(el) => { terminalDropContainer = el }"
          @select-split-pane-session="selectSplitPaneSession"
          @add-split-pane-session="createSplitPaneSession"
          @close-split-pane-session="closeSplitPaneSession"
          @send-to-batch="openBatchWithCommand"
          @clear-batch-initial="clearBatchInitialCommand"
          @close-snippet-palette="closeSnippetPalette"
          @clear-snippet-draft="clearSnippetDraftCommand"
          @save-as-snippet="openSnippetsPanelWithDraft"
        >
          <template #linked-ai>
            <div ref="linkedAiHost" class="ssh-linked-ai-host" />
          </template>
        </SshWorkspace>
      </div>
    </AppWorkspaceShell>

    <HostKeyMismatchDialog
      v-if="hostKeyMismatchVisible"
      :data="hostKeyMismatchData"
      @accept="handleHostKeyAccept"
      @reject="handleHostKeyReject"
    />

    <DecryptionFailedDialog
      v-if="decryptionFailedVisible"
      :data="decryptionFailedData"
      @edit="handleDecryptionFailedGoEdit"
      @dismiss="handleDecryptionFailedDismiss"
    />

    <KeyboardInteractiveDialog
      v-if="keyboardPrompt"
      :data="keyboardPrompt"
      @submit="handleKeyboardSubmit"
      @cancel="handleKeyboardCancel"
    />

    <AppDialogHost />
    <UploadConflictDialog />

    <OnboardingTips />

    <ShortcutsHelpOverlay
      :visible="shortcutsHelpVisible"
      @close="shortcutsHelpVisible = false"
    />

    <GlobalJumpPalette
      :visible="jumpPaletteVisible"
      :connections="connections"
      @close="jumpPaletteVisible = false"
      @connect="(id) => { jumpPaletteVisible = false; navigateQuickConnect(id) }"
      @open-home="() => { jumpPaletteVisible = false; navigateSshHome() }"
      @open-settings="() => { jumpPaletteVisible = false; openSettingsPage() }"
      @open-docker="() => { jumpPaletteVisible = false; handleEnterDocker() }"
    />
  </div>
</template>

<style scoped>
.app-container {
  /* Match BrowserWindow client area (see main.css note on 100vh clipping) */
  height: 100%;
  width: 100%;
  max-height: 100%;
  overflow: hidden;
  display: flex;
  flex-direction: column;
  position: relative;
  background: transparent;
}

.app-main-body {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  overflow: hidden;
}

.database-titlebar-slot {
  flex: 1;
  min-width: 0;
  height: 100%;
  container-type: inline-size;
}

.home-module {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  overflow: hidden;
}

.home-module > * {
  flex: 1;
  min-width: 0;
  min-height: 0;
}
</style>
