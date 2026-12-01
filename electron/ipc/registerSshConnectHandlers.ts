import { ipcMain, BrowserWindow, type WebContents } from 'electron'
import { SSH_HOST_KEY_CONFIRMATION_REQUIRED } from '../../shared/sshHostKeyConfirmation'
import { SSH_AUTH_PROMPT_TIMEOUT_MS, SSH_CONNECTION_CANCELLED, isSshConnectionCancelled, type SshConnectionStage } from '../../shared/sshConnectionProgress'
import {
  isValidUUID,
  isValidSshWriteData,
  AuthConnectionParams,
  validateConnectionParams,
  DecryptionError,
  safeWebContentsSend,
} from '../utils/validation'
import type { KeyboardInteractiveRequest, SSHCallbacks } from '../ssh/types'
import type { SessionLogManager } from '../ssh/sessionLog'
import { KnownHostsStore } from '../ssh/trust/knownHosts'
import { SSHManager } from '../ssh/manager'
import { SettingsStore } from '../store/settingsStore'
import { CredentialStore } from '../store/credentialStore'
import { configureWorkspaceTargets, workspaceScopes } from '../ai/workspace/workspaceScopes'
import { AiWorkspaceConnections } from '../ai/workspace/workspaceConnections'
import {
  broadcast,
  clearSessionOwner,
  getSessionsOwnedBy,
  setSessionOwner,
} from '../window/windowRegistry'

/** Batch SSH output as string chunks to reduce GC vs repeated string concat. */
const dataBatches: Map<string, string[]> = new Map()
let dataBatchScheduled = false
const startupNotices = new Map<string, string[]>()

type MainWindowGetter = () => BrowserWindow | null

function scheduleDataBatch() {
  if (dataBatchScheduled) return
  dataBatchScheduled = true
  setImmediate(() => {
    dataBatchScheduled = false
    for (const [sessionId, chunks] of dataBatches) {
      dataBatches.delete(sessionId)
      broadcast(`ssh:data:${sessionId}`, chunks.join(''))
    }
  })
}

function emitSshData(sessionId: string, data: string) {
  let chunks = dataBatches.get(sessionId)
  if (!chunks) {
    chunks = []
    dataBatches.set(sessionId, chunks)
  }
  chunks.push(data)
  scheduleDataBatch()
}

function queueStartupNotice(sessionId: string, message: string) {
  const notices = startupNotices.get(sessionId) || []
  notices.push(message)
  startupNotices.set(sessionId, notices)
}

/** Resolve secrets in main process only — never send them to the renderer. */
async function resolveAuthParams(
  params: AuthConnectionParams,
  credentialStore: CredentialStore,
): Promise<AuthConnectionParams> {
  let password = typeof params.password === 'string' ? params.password : ''
  let privateKey = params.privateKey

  if (!password && params.savedCredentialId && isValidUUID(params.savedCredentialId)) {
    password = (await credentialStore.getSavedCredentialPassword(params.savedCredentialId)) || ''
  }

  if (params.connectionId && isValidUUID(params.connectionId)) {
    const stored = await credentialStore.getConnectionForAuth(params.connectionId)
    if (stored) {
      if (!password) password = stored.password || ''
      if (!privateKey && stored.privateKey) privateKey = stored.privateKey
    }
  }

  return {
    host: params.host,
    port: params.port,
    username: params.username,
    password,
    privateKey,
    useAgent: params.useAgent,
    connectionId: params.connectionId,
    savedCredentialId: params.savedCredentialId,
  }
}

const latencyTimers = new Map<string, ReturnType<typeof setInterval>>()

const pendingKeyboard = new Map<
  string,
  { resolve: (answers: string[] | null) => void; timer: ReturnType<typeof setTimeout>; senderId: number }
>()

function createKeyboardHandler(sender: WebContents, connectionId: string, signal: AbortSignal, connectionName?: string) {
  return (req: KeyboardInteractiveRequest) =>
    new Promise<string[] | null>((resolve) => {
      let settled = false
      const settle = (answers: string[] | null) => {
        if (settled) return
        settled = true
        clearTimeout(timer)
        signal.removeEventListener('abort', cancel)
        pendingKeyboard.delete(req.requestId)
        safeWebContentsSend(sender, 'ssh:keyboardInteractiveClosed', req.requestId)
        resolve(answers)
      }
      const cancel = () => settle(null)
      const timer = setTimeout(cancel, SSH_AUTH_PROMPT_TIMEOUT_MS)
      pendingKeyboard.set(req.requestId, { resolve: settle, timer, senderId: sender.id })
      signal.addEventListener('abort', cancel, { once: true })
      if (signal.aborted) { cancel(); return }
      safeWebContentsSend(sender, 'ssh:keyboardInteractive', { ...req, connectionId, connectionName })
    })
}

export function clearLatencyTimers(): void {
  for (const [, timer] of latencyTimers) clearInterval(timer)
  latencyTimers.clear()
}

export function registerSshConnectHandlers(
  _getMainWindow: MainWindowGetter,
  sshManager: SSHManager,
  settingsStore: SettingsStore,
  credentialStore: CredentialStore,
  knownHosts: KnownHostsStore,
  sessionLog?: SessionLogManager,
  onConnected?: (connectionId: string, sessionId: string) => void,
): void {
  const ensureCredentialStoreReady = () => credentialStore.init()
  const ensureSettingsStoreReady = () => settingsStore.init()
  const ensureKnownHostsReady = () => knownHosts.init()
  const attempts = new Map<string, Set<AbortController>>()
  const sessionAttempts = new Map<string, Set<AbortController>>()
  const workspaceOwners = new Map<number, WebContents>()
  const workspace = new AiWorkspaceConnections({
    hasSession: id => sshManager.hasSession(id),
    disconnect: id => { sshManager.disconnect(id); clearSessionOwner(id); broadcast(`ssh:closed:${id}`) },
    cancel: (ownerId, connectionId) => {
      for (const controller of attempts.get(`${ownerId}:ai:${connectionId}`) || []) controller.abort()
      sshManager.rejectHostKey(connectionId)
    },
    notify: (ownerId, value) => {
      const sender = workspaceOwners.get(ownerId)
      if (sender) safeWebContentsSend(sender, 'ai:workspaceConnection', value)
    },
  })
  configureWorkspaceTargets((ownerId, connectionId) => {
    if (typeof ownerId !== 'number') return undefined
    const sessionId = workspace.sessionFor(ownerId, connectionId)
    const connection = credentialStore.getConnection(connectionId)
    if (!sessionId || !connection) return undefined
    return { connectionId, sessionId, name: connection.name, host: connection.host, port: connection.port || 22, username: connection.username, note: connection.note, group: credentialStore.getGroups().find(group => group.id === connection.group)?.name }
  })
  sshManager.registerSessionTeardownHook?.(id => workspace.closed(id))
  function beginAttempt(sender: WebContents, connectionId: string, sessionId?: string, purpose?: 'ai') {
    const key = purpose === 'ai' ? `${sender.id}:ai:${connectionId}` : `${sender.id}:${connectionId}`
    const controller = new AbortController()
    const set = attempts.get(key) || new Set<AbortController>()
    set.add(controller)
    attempts.set(key, set)
    const sessionKey = sessionId ? `${sender.id}:${sessionId}` : undefined
    const sessionSet = sessionKey ? sessionAttempts.get(sessionKey) || new Set<AbortController>() : undefined
    if (sessionKey && sessionSet) { sessionSet.add(controller); sessionAttempts.set(sessionKey, sessionSet) }
    const onDestroyed = () => controller.abort()
    sender.once?.('destroyed', onDestroyed)
    let finished = false
    const onProgress = (stage: SshConnectionStage) => safeWebContentsSend(sender, 'ssh:connectionProgress', { connectionId, stage })
    onProgress('connecting')
    return {
      signal: controller.signal,
      onProgress,
      finish(stage: SshConnectionStage) {
        if (finished) return
        finished = true
        controller.abort()
        sender.removeListener?.('destroyed', onDestroyed)
        if (sessionKey && sessionSet) {
          sessionSet.delete(controller)
          if (!sessionSet.size) sessionAttempts.delete(sessionKey)
        }
        set.delete(controller)
        if (!set.size) { attempts.delete(key); onProgress(stage) }
      },
    }
  }

  ipcMain.handle('ssh:cancelConnect', (event, connectionId: string) => {
    if (!isValidUUID(connectionId)) throw new Error('Invalid connection id')
    for (const controller of attempts.get(`${event.sender.id}:${connectionId}`) || []) controller.abort()
    sshManager.rejectHostKey(connectionId)
    safeWebContentsSend(event.sender, 'ssh:connectionProgress', { connectionId, stage: 'cancelled' })
  })

  function throwConnectionError(
    sender: WebContents,
    connectionId: string,
    error: unknown,
    previousPending?: ReturnType<SSHManager['getPendingHostKey']>,
    purpose?: 'ai',
  ): never {
    const pending = sshManager.getPendingHostKey(connectionId)
    if (pending && pending !== previousPending) {
      safeWebContentsSend(sender, 'ssh:hostKeyMismatch', {
        connectionId,
        host: pending.host,
        port: pending.port,
        existingFingerprint: pending.existingFingerprint,
        newFingerprint: pending.fingerprint,
        role: pending.role,
        ...(purpose === 'ai' ? { purpose } : {}),
      })
      throw new Error(SSH_HOST_KEY_CONFIRMATION_REQUIRED)
    }
    throw error
  }

  ipcMain.handle('ssh:takeStartupNotices', async (_event, sessionId: string) => {
    if (!isValidUUID(sessionId)) return []
    const notices = startupNotices.get(sessionId) || []
    startupNotices.delete(sessionId)
    return notices
  })

  // Host key management
  ipcMain.handle('ssh:listHostKeys', async () => {
    await ensureKnownHostsReady()
    return knownHosts.list()
  })

  ipcMain.handle('ssh:removeHostKey', async (_event, host: string, port: number) => {
    if (typeof host !== 'string' || !host.trim()) {
      throw new Error('Invalid host')
    }
    if (typeof port !== 'number' || port <= 0 || port > 65535 || !Number.isInteger(port)) {
      throw new Error('Invalid port')
    }
    await ensureKnownHostsReady()
    await knownHosts.remove(host, port)
  })

  ipcMain.handle('ssh:updateHostKey', async (_event, host: string, port: number, keyBuffer: Buffer) => {
    if (typeof host !== 'string' || !host.trim()) {
      throw new Error('Invalid host')
    }
    if (typeof port !== 'number' || port <= 0 || port > 65535 || !Number.isInteger(port)) {
      throw new Error('Invalid port')
    }
    if (!keyBuffer || !Buffer.isBuffer(keyBuffer)) {
      throw new Error('Invalid key buffer')
    }
    await ensureKnownHostsReady()
    const fingerprint = await knownHosts.updateHostKey(host, port, keyBuffer)
    return fingerprint
  })

  /**
   * Trust a host key returned by test/diagnose (public key as base64).
   * Used when the form tests a draft connection before formal connect has a session.
   */
  ipcMain.handle(
    'ssh:trustHostKey',
    async (_event, host: string, port: number, keyBase64: string) => {
      if (typeof host !== 'string' || !host.trim()) {
        throw new Error('Invalid host')
      }
      if (typeof port !== 'number' || port <= 0 || port > 65535 || !Number.isInteger(port)) {
        throw new Error('Invalid port')
      }
      if (typeof keyBase64 !== 'string' || !keyBase64.trim()) {
        throw new Error('Invalid host key')
      }
      let keyBuffer: Buffer
      try {
        keyBuffer = Buffer.from(keyBase64, 'base64')
      } catch {
        throw new Error('Invalid host key encoding')
      }
      if (!keyBuffer.length) {
        throw new Error('Invalid host key')
      }
      await ensureKnownHostsReady()
      return knownHosts.updateHostKey(host.trim(), port, keyBuffer)
    },
  )

  ipcMain.handle('ssh:getHostKeyFingerprint', async (_event, host: string, port: number) => {
    if (typeof host !== 'string' || !host.trim()) {
      throw new Error('Invalid host')
    }
    if (typeof port !== 'number' || port <= 0 || port > 65535 || !Number.isInteger(port)) {
      throw new Error('Invalid port')
    }
    await ensureKnownHostsReady()
    return knownHosts.getFingerprint(host, port) || null
  })

  // SSH test and connection — same Host Key / jump / shell policy as formal connect
  ipcMain.handle('ssh:testConnection', async (_event, connectionId: string) => {
    await Promise.all([ensureCredentialStoreReady(), ensureKnownHostsReady()])
    if (!isValidUUID(connectionId)) {
      throw new Error('Invalid connection id')
    }
    const connection = await credentialStore.getConnectionForAuth(connectionId)
    if (!connection) throw new Error('Connection not found')

    const { testSshConnection } = await import('../ssh/diagnosis/testConnection')
    return testSshConnection(
      {
        host: connection.host,
        port: connection.port || 22,
        username: connection.username,
        password: connection.password,
        privateKey: connection.privateKey,
        useAgent: connection.useAgent,
        jumpHost: connection.jumpHost,
        jumpPort: connection.jumpPort,
        jumpUsername: connection.jumpUsername,
        jumpPassword: connection.jumpPassword,
        jumpPrivateKey: connection.jumpPrivateKey,
        checkShell: true,
      },
      knownHosts,
    )
  })

  ipcMain.handle('ssh:testConnectionParams', async (_event, params: AuthConnectionParams) => {
    await Promise.all([ensureCredentialStoreReady(), ensureKnownHostsReady()])
    const validation = validateConnectionParams(params)
    if (!validation.valid) {
      throw new Error(validation.error)
    }
    const resolved = await resolveAuthParams(params, credentialStore)

    // Optional jump fields when form/list tests a draft connection
    const jumpHost =
      typeof (params as any).jumpHost === 'string' ? (params as any).jumpHost : undefined
    const jumpPort =
      typeof (params as any).jumpPort === 'number' ? (params as any).jumpPort : undefined
    const jumpUsername =
      typeof (params as any).jumpUsername === 'string' ? (params as any).jumpUsername : undefined
    const jumpPassword =
      typeof (params as any).jumpPassword === 'string' ? (params as any).jumpPassword : undefined
    const jumpPrivateKey =
      typeof (params as any).jumpPrivateKey === 'string' ? (params as any).jumpPrivateKey : undefined

    let storedJump:
      | {
          jumpHost?: string
          jumpPort?: number
          jumpUsername?: string
          jumpPassword?: string
          jumpPrivateKey?: string
          useAgent?: boolean
        }
      | undefined
    if (resolved.connectionId && isValidUUID(resolved.connectionId)) {
      const stored = await credentialStore.getConnectionForAuth(resolved.connectionId)
      if (stored) {
        storedJump = {
          jumpHost: stored.jumpHost,
          jumpPort: stored.jumpPort,
          jumpUsername: stored.jumpUsername,
          jumpPassword: stored.jumpPassword,
          jumpPrivateKey: stored.jumpPrivateKey,
          useAgent: stored.useAgent,
        }
      }
    }

    const { testSshConnection } = await import('../ssh/diagnosis/testConnection')
    return testSshConnection(
      {
        host: resolved.host,
        port: resolved.port,
        username: resolved.username,
        password: resolved.password,
        privateKey: resolved.privateKey,
        useAgent: storedJump?.useAgent,
        jumpHost: jumpHost ?? storedJump?.jumpHost,
        jumpPort: jumpPort ?? storedJump?.jumpPort,
        jumpUsername: jumpUsername ?? storedJump?.jumpUsername,
        jumpPassword: jumpPassword ?? storedJump?.jumpPassword,
        jumpPrivateKey: jumpPrivateKey ?? storedJump?.jumpPrivateKey,
        checkShell: true,
      },
      knownHosts,
    )
  })

  ipcMain.handle('ssh:diagnoseConnectionParams', async (_event, params: AuthConnectionParams) => {
    await Promise.all([ensureCredentialStoreReady(), ensureKnownHostsReady()])
    const validation = validateConnectionParams(params)
    if (!validation.valid) {
      throw new Error(validation.error)
    }
    const resolved = await resolveAuthParams(params, credentialStore)
    const jumpHost =
      typeof (params as any).jumpHost === 'string' ? (params as any).jumpHost : undefined
    const jumpPort =
      typeof (params as any).jumpPort === 'number' ? (params as any).jumpPort : undefined
    const jumpUsername =
      typeof (params as any).jumpUsername === 'string' ? (params as any).jumpUsername : undefined
    const jumpPassword =
      typeof (params as any).jumpPassword === 'string' ? (params as any).jumpPassword : undefined
    const jumpPrivateKey =
      typeof (params as any).jumpPrivateKey === 'string' ? (params as any).jumpPrivateKey : undefined
    const { diagnoseSshConnection } = await import('../ssh/diagnosis/diagnosis')
    return await diagnoseSshConnection(
      {
        ...resolved,
        jumpHost,
        jumpPort,
        jumpUsername,
        jumpPassword,
        jumpPrivateKey,
      },
      knownHosts,
    )
  })

  async function connectSaved(
    sender: WebContents,
    connectionId: string,
    purpose?: 'ai',
    reuseWorkspaceConnection = false,
  ): Promise<string> {
    if (!isValidUUID(connectionId)) {
      throw new Error('Invalid connection id')
    }
    if (purpose === 'ai' && sshManager.getPendingHostKey(connectionId)) throw new Error('Complete the pending host verification before opening an AI connection')
    const attempt = beginAttempt(sender, connectionId, undefined, purpose)
    try {
      await Promise.all([ensureCredentialStoreReady(), ensureKnownHostsReady()])
      if (attempt.signal.aborted) throw new Error(SSH_CONNECTION_CANCELLED)
      let connection
      try {
        connection = await credentialStore.getConnectionForAuth(connectionId)
      } catch (err) {
        if (DecryptionError.is(err)) {
          safeWebContentsSend(sender, 'ssh:decryptionFailed', {
            connectionId,
            field: err.field || 'password',
            message: err.message,
          })
        }
        throw err
      }
      if (!connection) {
        throw new Error(`Connection ${connectionId} not found`)
      }

      const callbacks: SSHCallbacks = {
        signal: attempt.signal,
        ...(purpose === 'ai' && { transportOnly: true }),
        onProgress: attempt.onProgress,
        onData: (sid, data) => {
          if (purpose !== 'ai') emitSshData(sid, data)
          if (sessionLog && settingsStore.getSessionLogEnabled()) {
            sessionLog.append(sid, { host: String(connection.host || ''), port: Number(connection.port) || 22 }, data)
          }
        },
        onNotice: queueStartupNotice,
        onClose: (sid) => {
          workspace.closed(sid)
          const timer = latencyTimers.get(sid)
          if (timer) clearInterval(timer)
          latencyTimers.delete(sid)
          startupNotices.delete(sid)
          clearSessionOwner(sid)
          sessionLog?.endSession(sid)
          broadcast(`ssh:closed:${sid}`)
        },
        onError: (sid, err) => {
          broadcast(`ssh:error:${sid}`, err)
        },
        onKeyboardInteractive: createKeyboardHandler(sender, connectionId, attempt.signal, connection.name),
      }
      const transportId = reuseWorkspaceConnection && !sshManager.getPendingHostKey(connectionId)
        ? workspace.sessionFor(sender.id, connectionId)
        : undefined
      const sharedTerminalId = transportId
        ? await sshManager.openWorkspaceTerminal(transportId, connection, callbacks)
        : undefined
      const sessionId = sharedTerminalId ?? await sshManager.connect(connection, callbacks)
      if (attempt.signal.aborted) { sshManager.disconnect(sessionId); throw new Error(SSH_CONNECTION_CANCELLED) }
      setSessionOwner(sessionId, sender.id)
      onConnected?.(connectionId, sessionId)
      attempt.finish('connected')
      return sessionId
    } catch (err: any) {
      attempt.finish(isSshConnectionCancelled(err) ? 'cancelled' : sshManager.getPendingHostKey(connectionId) ? 'host-key' : 'failed')
      throwConnectionError(sender, connectionId, err, undefined, purpose)
    }
  }

  ipcMain.handle('ssh:connect', (event, connectionId: string, reuseWorkspaceConnection?: boolean) =>
    connectSaved(event.sender, connectionId, undefined, reuseWorkspaceConnection === true))

  ipcMain.handle('ai:openWorkspaceConnection', (event, connectionId: string) => {
    if (!isValidUUID(connectionId)) throw new Error('Invalid connection id')
    const sender = event.sender
    if (!workspaceOwners.has(sender.id)) {
      workspaceOwners.set(sender.id, sender)
      sender.once?.('destroyed', () => { workspace.disposeOwner(sender.id); workspaceScopes.disposeOwner(sender.id); workspaceOwners.delete(sender.id) })
    }
    return workspace.open(sender.id, connectionId, () => connectSaved(sender, connectionId, 'ai'))
  })
  ipcMain.handle('ai:cancelWorkspaceConnection', (event, connectionId: string) => workspace.cancel(event.sender.id, connectionId))
  ipcMain.handle('ai:closeWorkspaceConnection', (event, sessionId: string) => workspace.close(event.sender.id, sessionId))
  ipcMain.handle('ssh:confirmHostKey', async (event, connectionId: string) => {
    if (!isValidUUID(connectionId)) {
      throw new Error('Invalid connection id')
    }
    const purpose = workspace.isPending(event.sender.id, connectionId) ? 'ai' as const : undefined
    // Capture resume id before confirm clears pending
    const resumeSessionId = sshManager.getPendingHostKeyResumeSessionId(connectionId)
    const previousPending = sshManager.getPendingHostKey(connectionId)
    const hadLiveSession = !!(resumeSessionId && sshManager.hasSession(resumeSessionId))
    // After host-key failure the live map is usually empty; still treat a known
    // resumeSessionId as in-place when the renderer already owns that tab.
    let sessionId: string
    const attempt = beginAttempt(event.sender, connectionId, resumeSessionId, purpose)
    try {
      const pending = sshManager.getPendingHostKey(connectionId)
      if (pending) {
        pending.callbacks = { ...pending.callbacks, signal: attempt.signal, onProgress: attempt.onProgress,
          onKeyboardInteractive: createKeyboardHandler(event.sender, connectionId, attempt.signal, pending.connection.name) }
      }
      sessionId = await sshManager.confirmHostKey(connectionId)
      if (attempt.signal.aborted) { sshManager.disconnect(sessionId); throw new Error(SSH_CONNECTION_CANCELLED) }
      attempt.finish('connected')
    } catch (err) {
      attempt.finish(isSshConnectionCancelled(err) ? 'cancelled' : sshManager.getPendingHostKey(connectionId) !== previousPending && sshManager.getPendingHostKey(connectionId) ? 'host-key' : 'failed')
      if (purpose === 'ai' && (!sshManager.getPendingHostKey(connectionId) || sshManager.getPendingHostKey(connectionId) === previousPending)) workspace.cancel(event.sender.id, connectionId)
      // Trusting a jump host can reveal another untrusted key on the target.
      throwConnectionError(event.sender, connectionId, err, previousPending, purpose)
    }
    if (sessionId) setSessionOwner(sessionId, event.sender.id)
    if (purpose === 'ai' && !workspace.complete(event.sender.id, connectionId, sessionId)) {
      sshManager.disconnect(sessionId)
      clearSessionOwner(sessionId)
      throw new Error(SSH_CONNECTION_CANCELLED)
    }
    if (sessionId) onConnected?.(connectionId, sessionId)
    // Notify TerminalTab when this was a reconnect-style resume (session id reused)
    if (resumeSessionId && resumeSessionId === sessionId) {
      // Always emit reconnected so an existing tab can clear disconnected state.
      // For first-connect confirm, no listener is bound yet — emit is harmless.
      broadcast(`ssh:reconnected:${sessionId}`)
    } else if (hadLiveSession) {
      broadcast(`ssh:reconnected:${sessionId}`)
    }
    return sessionId
  })

  ipcMain.handle('ssh:rejectHostKey', async (event, connectionId: string) => {
    if (!isValidUUID(connectionId)) throw new Error('Invalid connection id')
    sshManager.rejectHostKey(connectionId)
    workspace.cancel(event.sender.id, connectionId)
    safeWebContentsSend(event.sender, 'ssh:connectionProgress', { connectionId, stage: 'cancelled' })
  })

  ipcMain.handle(
    'ssh:replyKeyboardInteractive',
    (event, requestId: string, answers: string[] | null) => {
      if (typeof requestId !== 'string' || !requestId) return false
      const pending = pendingKeyboard.get(requestId)
      if (!pending || pending.senderId !== event.sender.id) return false
      clearTimeout(pending.timer)
      pendingKeyboard.delete(requestId)
      pending.resolve(Array.isArray(answers) ? answers.map((a) => String(a ?? '')) : null)
      return true
    },
  )

  ipcMain.handle('ssh:disconnect', (event, sessionId: string) => {
    if (!isValidUUID(sessionId)) {
      throw new Error('Invalid session id')
    }
    for (const controller of sessionAttempts.get(`${event.sender.id}:${sessionId}`) || []) controller.abort()
    const timer = latencyTimers.get(sessionId)
    if (timer) {
      clearInterval(timer)
      latencyTimers.delete(sessionId)
    }
    startupNotices.delete(sessionId)
    clearSessionOwner(sessionId)
    sessionLog?.endSession(sessionId)
    sshManager.disconnect(sessionId)
  })

  /** In-place reconnect: same sessionId, new SSH+shell (keeps TerminalTab mounted). */
  ipcMain.handle('ssh:reconnect', async (event, sessionId: string, connectionId: string) => {
    if (!isValidUUID(sessionId)) throw new Error('Invalid session id')
    if (!isValidUUID(connectionId)) throw new Error('Invalid connection id')
    const attempt = beginAttempt(event.sender, connectionId, sessionId)
    try {
      await Promise.all([ensureCredentialStoreReady(), ensureKnownHostsReady()])
      if (attempt.signal.aborted) throw new Error(SSH_CONNECTION_CANCELLED)

      // A previous reconnect may have completed even if its IPC reply was lost.
      // Do not tear down that healthy session when the renderer retries.
      const liveSession = sshManager.getSessionSnapshot(sessionId)
      if (liveSession && liveSession.connectionId !== connectionId) {
        throw new Error('Session belongs to a different connection')
      }
      if (liveSession) {
        setSessionOwner(sessionId, event.sender.id)
        broadcast(`ssh:reconnected:${sessionId}`)
        attempt.finish('connected')
        return sessionId
      }

      let connection
      try {
        connection = await credentialStore.getConnectionForAuth(connectionId)
      } catch (err) {
        if (DecryptionError.is(err)) {
          safeWebContentsSend(event.sender, 'ssh:decryptionFailed', {
            connectionId,
            field: err.field || 'password',
            message: err.message,
          })
        }
        throw err
      }
      if (!connection) throw new Error(`Connection ${connectionId} not found`)

      const timer = latencyTimers.get(sessionId)
      if (timer) {
        clearInterval(timer)
        latencyTimers.delete(sessionId)
      }

      const id = await sshManager.reconnect(sessionId, connection, {
        signal: attempt.signal,
        onProgress: attempt.onProgress,
        onData: (sid, data) => {
          emitSshData(sid, data)
          if (sessionLog && settingsStore.getSessionLogEnabled()) {
            sessionLog.append(sid, { host: String(connection.host || ''), port: Number(connection.port) || 22 }, data)
          }
        },
        onNotice: queueStartupNotice,
        onClose: (sid) => {
          clearSessionOwner(sid)
          sessionLog?.endSession(sid)
          broadcast(`ssh:closed:${sid}`)
        },
        onError: (sid, err) => {
          broadcast(`ssh:error:${sid}`, err)
        },
        onKeyboardInteractive: createKeyboardHandler(event.sender, connectionId, attempt.signal, connection.name),
      })
      if (attempt.signal.aborted) { sshManager.disconnect(id); throw new Error(SSH_CONNECTION_CANCELLED) }
      setSessionOwner(id, event.sender.id)
      onConnected?.(connectionId, id)
      broadcast(`ssh:reconnected:${id}`)
      attempt.finish('connected')
      return id
    } catch (err: any) {
      attempt.finish(isSshConnectionCancelled(err) ? 'cancelled' : sshManager.getPendingHostKey(connectionId) ? 'host-key' : 'failed')
      throwConnectionError(event.sender, connectionId, err)
    }
  })

  ipcMain.on('ssh:write', (_event, sessionId: string, data: string) => {
    if (!isValidUUID(sessionId)) return
    if (!isValidSshWriteData(data)) return
    const ok = sshManager.write(sessionId, data)
    if (!ok) {
      console.warn('[ssh:write] Session not writable, possible disconnect:', sessionId)
      sshManager.discardDeadSession(sessionId)
      clearSessionOwner(sessionId)
      broadcast(`ssh:error:${sessionId}`, 'Connection lost')
    }
  })

  ipcMain.on('ssh:outputFlowControl', (event, sessionId: string, paused: boolean) => {
    if (!isValidUUID(sessionId) || typeof paused !== 'boolean') return
    if (!getSessionsOwnedBy(event.sender.id).includes(sessionId)) return
    sshManager.setOutputPaused(sessionId, paused)
  })

  ipcMain.on('ssh:resize', (_event, sessionId: string, cols: number, rows: number) => {
    if (!isValidUUID(sessionId)) return
    if (typeof cols !== 'number' || cols <= 0 || cols > 1000 || !Number.isInteger(cols)) return
    if (typeof rows !== 'number' || rows <= 0 || rows > 1000 || !Number.isInteger(rows)) return
    sshManager.resize(sessionId, cols, rows)
  })

  // Latency monitors
  ipcMain.handle('ssh:startLatencyMonitor', async (_event, sessionId: string) => {
    if (!isValidUUID(sessionId)) {
      throw new Error('Invalid session id')
    }
    if (latencyTimers.has(sessionId)) return

    await ensureSettingsStoreReady()
    const interval = settingsStore.getLatencyIntervalMs()

    const measure = async () => {
      if (!sshManager.hasSession(sessionId)) {
        clearInterval(latencyTimers.get(sessionId))
        latencyTimers.delete(sessionId)
        return
      }
      try {
        const latency = await sshManager.measureLatency(sessionId)
        broadcast(`ssh:latency:${sessionId}`, latency)
      } catch {
        broadcast(`ssh:latency:${sessionId}`, -1)
      }
    }

    const timer = setInterval(measure, interval)
    latencyTimers.set(sessionId, timer)

    measure()
  })

  ipcMain.handle('ssh:stopLatencyMonitor', (_event, sessionId: string) => {
    if (!isValidUUID(sessionId)) return
    const timer = latencyTimers.get(sessionId)
    if (timer) {
      clearInterval(timer)
      latencyTimers.delete(sessionId)
    }
  })

  ipcMain.handle('ssh:measureLatency', async (_event, sessionId: string) => {
    if (!isValidUUID(sessionId)) {
      throw new Error('Invalid session id')
    }
    return await sshManager.measureLatency(sessionId)
  })
}
