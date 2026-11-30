import { ref, computed, watch, onMounted, onBeforeUnmount, type Ref } from 'vue'
import { addAppEventListener, removeAppEventListener, type AppEvent } from '@/utils/shared/appEvents'
import { ElMessage } from 'element-plus/es/components/message/index'
import type { Connection } from '../../env.d'
import { t } from '../../i18n'
import type { TerminalPwdTracker } from '@/domain/terminal/types'
import { clearAutoReconnectAttempts } from './useAutoReconnectBudget'
import { sshConnectFailureKey } from '@/utils/session/sshDisconnectReason'
import { clearSftpListedCwd, getSftpListedCwd, setSftpListedCwd } from '@/utils/sftp/sftpListedCwd'
import type { Session, ConnectionGroup } from '@/domain/session/types'
import { createConnectionAttemptGate } from '@/utils/connections/connectionAttemptGate'
import { isSshHostKeyConfirmationRequired } from '@shared/sshHostKeyConfirmation'
import { isSshConnectionCancelled, type SshConnectionStage } from '@shared/sshConnectionProgress'
import { TERMINAL_LABEL_MAX_LENGTH } from '@shared/types/settings'

export type { Session, ConnectionGroup }

export const HOME_ID = '__home__'

interface SessionOpenOptions {
  activateWorkspace?: boolean
  preserveActiveSession?: boolean
  reuseWorkspaceConnection?: boolean
}

export interface SidebarDeps {
  sidebarVisible: Ref<boolean>
  aiSidebarVisible: Ref<boolean>
  sidebarGroupId: Ref<string | null>
  sidebarSessionId: Ref<string | null>
  fileSidebarRef: Ref<any>
  setSidebarTarget: (groupId: string | null, sessionId: string | null) => void
  syncSidebarState: () => void
}

export function useSessionManager(deps: {
  pwdTracker: TerminalPwdTracker
  disposeAiSession?: (sessionId: string) => void
}) {
  const connections = ref<Connection[]>([])
  const recentConnections = ref<Connection[]>([])
  const groups = ref<ConnectionGroup[]>([])
  const activeGroupId = ref<string>(HOME_ID)
  const pendingConnectionIds = ref<Set<string>>(new Set())
  const connectionStages = ref<Record<string, SshConnectionStage>>({})
  const connectionErrors = ref<Record<string, string>>({})
  const connectionFailureMessages = new Map<string, { close: () => void }>()
  function clearConnectionError(connectionId: string) {
    connectionFailureMessages.get(connectionId)?.close()
    connectionFailureMessages.delete(connectionId)
    const next = { ...connectionErrors.value }
    delete next[connectionId]
    connectionErrors.value = next
  }
  const connectingConnectionIds = computed(() => new Set([...pendingConnectionIds.value, ...Object.keys(connectionStages.value)]))
  let unsubProgress: (() => void) | undefined

  let sidebar: SidebarDeps | null = null

  function connectSidebar(s: SidebarDeps) {
    sidebar = s
  }

  function requireSidebar(): SidebarDeps {
    if (!sidebar) {
      throw new Error('Sidebar deps not connected. Call connectSidebar() before using session operations.')
    }
    return sidebar
  }

  const isHomeActive = computed(() => activeGroupId.value === HOME_ID)

  const activeGroup = computed(() => {
    if (isHomeActive.value) return null
    return groups.value.find((g) => g.connectionId === activeGroupId.value) || null
  })

  const activeSessionId = computed(() => activeGroup.value?.activeSessionId || null)

  const activeSession = computed(() => {
    if (!activeGroup.value?.activeSessionId) return null
    return (
      activeGroup.value.sessions.find((s) => s.id === activeGroup.value!.activeSessionId) || null
    )
  })

  function getLastSessionId(group: ConnectionGroup | null): string | null {
    if (!group || group.sessions.length === 0) return null
    return group.sessions[group.sessions.length - 1].id
  }

  function getGroupByConnectionId(connectionId: string | null): ConnectionGroup | null {
    if (!connectionId) return null
    return groups.value.find((g) => g.connectionId === connectionId) || null
  }

  function getGroupBySessionId(sessionId: string): ConnectionGroup | null {
    return (
      groups.value.find((g) => g.sessions.some((s) => s.id === sessionId)) || null
    )
  }

  function renameSession(sessionId: string, label: string) {
    const session = getGroupBySessionId(sessionId)?.sessions.find((item) => item.id === sessionId)
    if (!session) return
    session.label = label.trim().slice(0, TERMINAL_LABEL_MAX_LENGTH) || undefined
    schedulePersistWorkspace()
  }

  async function loadConnections() {
    connections.value = await window.LiteConnect.getConnections()
  }

  async function loadRecentConnections() {
    recentConnections.value = await window.LiteConnect.getRecentConnections()
  }

  function hydrateConnectionData(data: { connections: Connection[]; recentConnections: Connection[] }) {
    connections.value = [...data.connections]
    recentConnections.value = [...data.recentConnections]
  }

  async function initSessionPwd(sessionId: string) {
    try {
      const home = (await window.LiteConnect.sftpExecHome(sessionId)).trim()
      if (home) {
        deps.pwdTracker.initSession(sessionId, home)
        if (!getSftpListedCwd(sessionId)) setSftpListedCwd(sessionId, home)
      }
    } catch (err) {
      console.warn('[PWD] Failed to initialize session home:', err)
    }
  }

  /**
   * Serialize connects per connectionId so concurrent multi-tab reconnects
   * each get their own session (instead of silently dropping the second call).
   * Entry points are deduplicated separately; explicit new-terminal actions
   * still create one session per request for the intentional multi-session UX.
   */
  let persistTimer: ReturnType<typeof setTimeout> | null = null
  let workspaceReady = false

  function schedulePersistWorkspace() {
    if (!workspaceReady) return
    if (persistTimer) clearTimeout(persistTimer)
    persistTimer = setTimeout(() => {
      persistTimer = null
      void persistWorkspaceTabs()
    }, 400)
  }

  async function persistWorkspaceTabs() {
    try {
      const enabled = await window.LiteConnect.getWorkspaceRestoreEnabled?.()
      if (!enabled) return
      if (groups.value.length === 0) {
        await window.LiteConnect.setWorkspaceTabs(null)
        return
      }
      await window.LiteConnect.setWorkspaceTabs({
        version: 1,
        homeActive: activeGroupId.value === HOME_ID,
        activeConnectionId: activeGroupId.value === HOME_ID ? null : activeGroupId.value,
        groups: groups.value.map((g) => ({
          connectionId: g.connectionId,
          sessionCount: g.sessions.length,
          sessionIds: g.sessions.map((session) => session.id),
          sessionLabels: Object.fromEntries(g.sessions.flatMap((session) => session.label ? [[session.id, session.label]] : [])),
          activeIndex: Math.max(
            0,
            g.sessions.findIndex((s) => s.id === g.activeSessionId),
          ),
        })),
      })
    } catch {
      // ignore persist failures
    }
  }

  function restorePendingGroup(
    conn: Connection,
    sessionCount: number,
    activeIndex: number,
    sessionIds?: string[],
    sessionLabels?: Record<string, string>,
  ) {
    if (groups.value.some((g) => g.connectionId === conn.id)) return
    const count = Math.max(1, Math.min(8, sessionCount))
    const sessions: Session[] = []
    for (let i = 0; i < count; i++) {
      const id = sessionIds?.[i] || crypto.randomUUID()
      sessions.push({
        id,
        connectionId: conn.id,
        connectionName: conn.name,
        tabNumber: i + 1,
        label: sessionLabels?.[id],
        pending: true,
      })
    }
    const idx = Math.min(Math.max(0, activeIndex), sessions.length - 1)
    groups.value.push({
      connectionId: conn.id,
      connectionName: conn.name,
      sessions,
      activeSessionId: sessions[idx].id,
      nextTabNumber: count + 1,
    })
  }

  async function restoreWorkspaceTabs() {
    try {
      const enabled = await window.LiteConnect.getWorkspaceRestoreEnabled?.()
      if (!enabled) return
      const saved = await window.LiteConnect.getWorkspaceTabs()
      if (!saved?.groups?.length) return
      if (connections.value.length === 0) await loadConnections()
      for (const g of saved.groups) {
        const conn = connections.value.find((c) => c.id === g.connectionId)
        if (!conn) continue
        restorePendingGroup(conn, g.sessionCount, g.activeIndex, g.sessionIds, g.sessionLabels)
      }
      if (saved.homeActive || !saved.activeConnectionId) {
        activeGroupId.value = HOME_ID
      } else if (groups.value.some((g) => g.connectionId === saved.activeConnectionId)) {
        activeGroupId.value = saved.activeConnectionId
      } else if (groups.value[0]) {
        activeGroupId.value = groups.value[0].connectionId
      }
    } catch {
      // ignore
    } finally {
      workspaceReady = true
    }
  }

  watch(
    () =>
      groups.value.map((g) => `${g.connectionId}:${g.sessions.length}:${g.activeSessionId}`).join('|')
      + `|${activeGroupId.value}`,
    () => schedulePersistWorkspace(),
  )

  watch(() => Object.values(connectionStages.value).includes('x11'), (waiting, _previous, onCleanup) => {
    if (!waiting) return
    const message = ElMessage.info({ message: t('connections.stageX11Notice'), duration: 0, showClose: true })
    onCleanup(() => message.close())
  })

  function onWorkspaceRestoreSetting(e: AppEvent<'workspace-restore-settings-change'>) {
    const enabled = e.detail?.enabled === true
    if (enabled) void persistWorkspaceTabs()
  }

  onMounted(() => {
    addAppEventListener('workspace-restore-settings-change', onWorkspaceRestoreSetting)
    unsubProgress = window.LiteConnect.onSshConnectionProgress?.(({ connectionId, stage }) => {
      if (stage === 'connected' || stage === 'connecting') clearConnectionError(connectionId)
      const next = { ...connectionStages.value }
      if (['failed', 'cancelled', 'connected'].includes(stage)) delete next[connectionId]
      else next[connectionId] = stage
      connectionStages.value = next
    })
  })
  onBeforeUnmount(() => {
    unsubProgress?.()
    connectionFailureMessages.forEach(message => message.close())
    connectionFailureMessages.clear()
    removeAppEventListener('workspace-restore-settings-change', onWorkspaceRestoreSetting)
  })

  const connectTail = new Map<string, Promise<void>>()
  const entryAttemptGate = createConnectionAttemptGate<string | null>()

  function setConnectionPending(connectionId: string, pending: boolean) {
    const next = new Set(pendingConnectionIds.value)
    if (pending) next.add(connectionId)
    else next.delete(connectionId)
    pendingConnectionIds.value = next
  }

  async function createSession(
    connectionId: string,
    options: SessionOpenOptions = {},
  ): Promise<string | null> {
    const activateWorkspace = options.activateWorkspace !== false
    const prev = connectTail.get(connectionId) ?? Promise.resolve()
    let release!: () => void
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    const chained = prev.catch(() => {}).then(() => gate)
    connectTail.set(connectionId, chained)

    await prev.catch(() => {})
    clearConnectionError(connectionId)
    try {
      let conn = connections.value.find((c) => c.id === connectionId)
      if (!conn) {
        await loadConnections()
        conn = connections.value.find((c) => c.id === connectionId)
      }
      if (!conn) return null

      const sessionId = options.reuseWorkspaceConnection
        ? await window.LiteConnect.sshConnect(connectionId, true)
        : await window.LiteConnect.sshConnect(connectionId)
      // 真正连上后清零自动重试计数
      clearAutoReconnectAttempts(connectionId, sessionId)
      void initSessionPwd(sessionId)
      conn = connections.value.find((c) => c.id === connectionId) || conn
      let group = groups.value.find((g) => g.connectionId === connectionId)

      // Defensive: skip if this session id is already listed (should not happen after
      // main-process stopped sharing in-flight connect promises).
      if (group?.sessions.some((s) => s.id === sessionId)) {
        if (!options.preserveActiveSession || !group.activeSessionId) group.activeSessionId = sessionId
        if (activateWorkspace) activeGroupId.value = connectionId
        return sessionId
      }

      const session: Session = {
        id: sessionId,
        connectionId,
        connectionName: conn.name,
        tabNumber: 0,
      }

      if (group) {
        session.tabNumber = group.nextTabNumber++
        group.sessions.push(session)
        if (!options.preserveActiveSession || !group.activeSessionId) group.activeSessionId = sessionId
      } else {
        session.tabNumber = 1
        group = {
          connectionId,
          connectionName: conn.name,
          sessions: [session],
          activeSessionId: sessionId,
          nextTabNumber: 2,
        }
        groups.value.push(group)
      }

      if (activateWorkspace) {
        activeGroupId.value = connectionId
        const sb = requireSidebar()
        sb.setSidebarTarget(connectionId, sessionId)
        sb.aiSidebarVisible.value = false
        sb.sidebarVisible.value = true
      }
      await window.LiteConnect.recordRecentConnection(connectionId)
      await loadRecentConnections()
      // Reflect useCount / lastConnectedAt in local list when stats are enabled
      try {
        const statsOn = await window.LiteConnect.getConnectionUsageStatsEnabled()
        if (statsOn) {
          const now = Date.now()
          connections.value = connections.value.map((item) =>
            item.id === connectionId
              ? {
                  ...item,
                  useCount: (item.useCount || 0) + 1,
                  lastConnectedAt: now,
                }
              : item,
          )
        }
      } catch {
        // ignore stats refresh failures
      }
      return sessionId
    } catch (err: any) {
      if (isSshHostKeyConfirmationRequired(err) || isSshConnectionCancelled(err)) return null
      console.error('SSH connection failed:', err)
      const raw = err?.message || ''
      const detailKey = sshConnectFailureKey(raw)
      const reason = detailKey ? t(detailKey) : (raw || t('terminal.connectFailureHint'))
      connectionErrors.value = { ...connectionErrors.value, [connectionId]: reason }
      const connection = connections.value.find((item) => item.id === connectionId)
        || recentConnections.value.find((item) => item.id === connectionId)
      const message = ElMessage.error({
        message: connection
          ? t('terminal.connectFailedWithTarget', { name: connection.name, host: connection.host, reason })
          : (raw ? reason : t('terminal.connectFailed')),
        duration: 0, showClose: true, grouping: true,
      })
      if (message) connectionFailureMessages.set(connectionId, message)
      return null
    } finally {
      release()
      if (connectTail.get(connectionId) === chained) {
        connectTail.delete(connectionId)
      }
    }
  }

  function connectFromEntry(connectionId: string, options?: SessionOpenOptions) {
    if (connectionStages.value[connectionId] === 'host-key') return Promise.resolve(null)
    return entryAttemptGate.run(
      connectionId,
      () => createSession(connectionId, options),
      setConnectionPending,
    )
  }

  function onConnect(connectionId: string, options?: SessionOpenOptions) {
    return connectFromEntry(connectionId, options)
  }
  async function cancelConnection(connectionId: string) {
    try { await window.LiteConnect.sshCancelConnect(connectionId) }
    catch (error) { console.error('Failed to cancel SSH connection:', error); ElMessage.error(t('terminal.connectFailed')) }
  }

  function syncConnectionName(connection: Connection) {
    connections.value = connections.value.map((item) =>
      item.id === connection.id ? { ...item, ...connection } : item,
    )
    recentConnections.value = recentConnections.value.map((item) =>
      item.id === connection.id ? { ...item, ...connection } : item,
    )

    const group = groups.value.find((item) => item.connectionId === connection.id)
    if (!group) return

    group.connectionName = connection.name
    for (const session of group.sessions) {
      session.connectionName = connection.name
    }
  }

  function onSelectGroup(connectionId: string) {
    activeGroupId.value = connectionId
  }

  function onSelectHome() {
    activeGroupId.value = HOME_ID
  }

  function onQuickConnect(connectionId: string) {
    return connectFromEntry(connectionId)
  }

  async function onCloseGroup(connectionId: string) {
    clearAutoReconnectAttempts(connectionId)
    const group = getGroupByConnectionId(connectionId)
    if (!group) return

    const sessionIds = group.sessions.map((s) => s.id)
    for (const sessionId of sessionIds) {
      deps.disposeAiSession?.(sessionId)
      try {
        await window.LiteConnect.sshDisconnect(sessionId)
      } catch {}
    }

    const idx = groups.value.findIndex((g) => g.connectionId === connectionId)
    if (idx !== -1) groups.value.splice(idx, 1)

    const sb = requireSidebar()
    if (sb.sidebarGroupId.value === connectionId) {
      sb.setSidebarTarget(null, null)
    }

    if (activeGroupId.value === connectionId) {
      activeGroupId.value = groups.value.length > 0 ? groups.value[0].connectionId : HOME_ID
    }

    sb.syncSidebarState()
  }

  function removeSessionFromState(sessionId: string) {
    deps.disposeAiSession?.(sessionId)
    const group = getGroupBySessionId(sessionId)
    if (!group) return

    const idx = group.sessions.findIndex((s) => s.id === sessionId)
    if (idx === -1) return

    group.sessions.splice(idx, 1)
    deps.pwdTracker.removeSession(sessionId)
    clearSftpListedCwd(sessionId)
    const sb = requireSidebar()
    sb.fileSidebarRef.value?.clearSessionState(sessionId)

    if (group.activeSessionId === sessionId) {
      group.activeSessionId = getLastSessionId(group)
    }

    if (
      sb.sidebarGroupId.value === group.connectionId &&
      sb.sidebarSessionId.value === sessionId
    ) {
      sb.sidebarSessionId.value =
        group.activeSessionId || getLastSessionId(group)
    }

    if (group.sessions.length === 0) {
      const groupIdx = groups.value.findIndex(
        (item) => item.connectionId === group.connectionId,
      )
      if (groupIdx !== -1) groups.value.splice(groupIdx, 1)

      if (sb.sidebarGroupId.value === group.connectionId) {
        sb.setSidebarTarget(null, null)
      }

      if (activeGroupId.value === group.connectionId) {
        activeGroupId.value =
          groups.value.length > 0 ? groups.value[0].connectionId : HOME_ID
      }
    }

    sb.syncSidebarState()
  }

  async function onCloseSession(sessionId: string) {
    const group = getGroupBySessionId(sessionId)
    if (group) clearAutoReconnectAttempts(group.connectionId, sessionId)
    deps.disposeAiSession?.(sessionId)
    await window.LiteConnect.sshDisconnect(sessionId)
    removeSessionFromState(sessionId)
  }

  function onSessionClosed(sessionId: string) {
    removeSessionFromState(sessionId)
  }

  function onSelectSession(sessionId: string) {
    if (!activeGroup.value) return
    activeGroup.value.activeSessionId = sessionId
    requireSidebar().setSidebarTarget(activeGroup.value.connectionId, sessionId)
  }

  function hasOpenSession(sessionId: string): boolean {
    return groups.value.some((g) => g.sessions.some((s) => s.id === sessionId))
  }

  /**
   * Attach a main-process session that already exists (e.g. after Host Key confirm
   * on first connect). Avoids orphan sessions that never get a TerminalTab.
   */
  async function adoptSession(connectionId: string, sessionId: string, options: SessionOpenOptions = {}) {
    if (!sessionId || hasOpenSession(sessionId)) return

    let conn = connections.value.find((c) => c.id === connectionId)
    if (!conn) {
      await loadConnections()
      conn = connections.value.find((c) => c.id === connectionId)
    }
    if (!conn) return

    clearAutoReconnectAttempts(connectionId, sessionId)
    void initSessionPwd(sessionId)

    const session: Session = {
      id: sessionId,
      connectionId,
      connectionName: conn.name,
      tabNumber: 0,
    }

    let group = groups.value.find((g) => g.connectionId === connectionId)
    if (group) {
      session.tabNumber = group.nextTabNumber++
      group.sessions.push(session)
      if (!options.preserveActiveSession || !group.activeSessionId) group.activeSessionId = sessionId
    } else {
      session.tabNumber = 1
      group = {
        connectionId,
        connectionName: conn.name,
        sessions: [session],
        activeSessionId: sessionId,
        nextTabNumber: 2,
      }
      groups.value.push(group)
    }

    if (options.activateWorkspace !== false) {
      activeGroupId.value = connectionId
      const sb = requireSidebar()
      sb.setSidebarTarget(connectionId, sessionId)
      sb.aiSidebarVisible.value = false
      sb.sidebarVisible.value = true
    }
    await window.LiteConnect.recordRecentConnection(connectionId)
    await loadRecentConnections()
  }

  return {
    HOME_ID,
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
    activeSessionId,
    activeSession,
    createSession,
    adoptSession,
    hasOpenSession,
    onConnect,
    onCloseGroup,
    onCloseSession,
    removeSessionFromState,
    syncConnectionName,
    onSelectGroup,
    onSelectHome,
    onQuickConnect,
    onSelectSession,
    onSessionClosed,
    loadConnections,
    loadRecentConnections,
    hydrateConnectionData,
    getGroupByConnectionId,
    getGroupBySessionId,
    renameSession,
    getLastSessionId,
    connectSidebar,
    restoreWorkspaceTabs,
  }
}
