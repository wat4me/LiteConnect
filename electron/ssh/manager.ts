import { KnownHostsStore } from './trust/knownHosts'
import { v4 as uuidv4 } from 'uuid'
import { ConnectionService, sshTransportProfile } from './connectionService'
import { resolveConnectionX11 } from './connectionX11'
import { disposeSshChannel } from './clientCleanup'
import type { ClientChannel } from 'ssh2'
import { SSH_CONNECTION_CANCELLED } from '../../shared/sshConnectionProgress'
import { SftpSession, type ExecOutput } from './sftp/sftpSession'
import { TransferRunner } from './transfer/transferRunner'
import { closeLocalForwardServers } from './localForwards'
import { closeRemoteForwards } from './remoteForwards'
import { destroyX11Sockets } from './x11/x11'
import { t } from '../i18n'
import { collectExecChannel, type SessionExecResult } from './sessionExec'
import type {
  Connection,
  FileEntry,
  PendingHostKey,
  Session,
  SessionSnapshot,
  DirTransferOptions,
  DirTransferProgressStats,
  DirTransferResult,
  SftpTransferOptions,
  SSHCallbacks,
} from './types'

export type {
  FileEntry,
  TransferConflictStrategy,
  SftpTransferOptions,
  DirTransferOptions,
  DirTransferProgressStats,
  DirTransferResult,
  HostKeyVerifyResult,
  HostKeyVerifier,
  PendingHostKey,
  SessionSnapshot,
  McpShellChannel,
} from './types'
export type { SessionExecResult } from './sessionExec'

export class SSHManager {
  private sessions: Map<string, Session> = new Map()
  private decoders: Map<string, TextDecoder> = new Map()
  private sharedTerminals = new Map<string, { transportId: string; onClose: () => void }>()
  private knownHosts: KnownHostsStore
  /**
   * Per-session connection generation. Bumped on connect/reconnect/disconnect so
   * late close/error from a torn-down client never notifies the renderer.
   */
  private sessionEpoch = new Map<string, number>()
  private pendingHostKeys: Map<string, PendingHostKey> = new Map()
  /** Session teardown listeners for main-process integrations. Not exposed to renderer. */
  private sessionTeardownHooks = new Set<(sessionId: string) => void>()

  private connection: ConnectionService
  private sftp: SftpSession
  private transfers: TransferRunner

  private bumpSessionEpoch(sessionId: string): number {
    const next = (this.sessionEpoch.get(sessionId) || 0) + 1
    this.sessionEpoch.set(sessionId, next)
    return next
  }

  private getSessionEpoch(sessionId: string): number {
    return this.sessionEpoch.get(sessionId) || 0
  }

  /** Public read of session generation for main-process integration guards. */
  getSessionGeneration(sessionId: string): number {
    return this.getSessionEpoch(sessionId)
  }

  /**
   * Register a hook invoked when a session is cleaned up (disconnect / reconnect / quit).
   * Returns unsubscribe. Hooks must be idempotent and must not throw.
   */
  registerSessionTeardownHook(hook: (sessionId: string) => void): () => void {
    this.sessionTeardownHooks.add(hook)
    return () => {
      this.sessionTeardownHooks.delete(hook)
    }
  }

  private notifySessionTeardown(sessionId: string): void {
    for (const hook of this.sessionTeardownHooks) {
      try {
        hook(sessionId)
      } catch {}
    }
  }

  /**
   * Open a controlled OpenSSH StreamLocal channel on the session's client.
   * Does not expose the sessions Map. Rejects when session is gone or generation is stale.
    * Socket path is supplied only by trusted main-process integrations.
   */
  openStreamLocal(
    sessionId: string,
    remoteSocketPath: string,
    generation: number,
  ): Promise<NodeJS.ReadWriteStream> {
    if (!remoteSocketPath || typeof remoteSocketPath !== 'string') {
      return Promise.reject(new Error('Invalid remote socket path'))
    }
    if (this.getSessionEpoch(sessionId) !== generation) {
      return Promise.reject(new Error('SSH session generation changed'))
    }
    const session = this.sessions.get(sessionId)
    if (!session?.client) {
      return Promise.reject(new Error('SSH session not connected'))
    }
    const client = session.client
    return new Promise((resolve, reject) => {
      // Re-check generation before channel open callback can race reconnect
      if (this.getSessionEpoch(sessionId) !== generation || this.sessions.get(sessionId) !== session) {
        reject(new Error('SSH session generation changed'))
        return
      }
      try {
        client.openssh_forwardOutStreamLocal(remoteSocketPath, (err, stream) => {
          if (this.getSessionEpoch(sessionId) !== generation || this.sessions.get(sessionId) !== session) {
            try {
              stream?.destroy?.()
            } catch {}
            try {
              stream?.close?.()
            } catch {}
            reject(new Error('SSH session generation changed'))
            return
          }
          if (err || !stream) {
            reject(err instanceof Error ? err : new Error(err ? String(err) : 'StreamLocal open failed'))
            return
          }
          resolve(stream)
        })
      } catch (err) {
        reject(err instanceof Error ? err : new Error(String(err)))
      }
    })
  }

  /**
   * Extra interactive PTY shell on an existing SSH client (MCP agent channel).
   * Does not replace the user-visible terminal stream.
   */
  openShellChannel(
    sessionId: string,
    generation: number,
    opts: { term?: string; cols: number; rows: number },
  ): Promise<ClientChannel> {
    const cols = opts.cols
    const rows = opts.rows
    const term = opts.term || 'xterm-256color'
    if (this.getSessionEpoch(sessionId) !== generation) {
      return Promise.reject(new Error('SSH session generation changed'))
    }
    const session = this.sessions.get(sessionId)
    if (!session?.client) return Promise.reject(new Error('SSH session not connected'))
    return new Promise((resolve, reject) => {
      if (this.getSessionEpoch(sessionId) !== generation || this.sessions.get(sessionId) !== session) {
        reject(new Error('SSH session generation changed'))
        return
      }
      try {
        session.client.shell({ term, cols, rows }, (err, channel) => {
          if (this.getSessionEpoch(sessionId) !== generation || this.sessions.get(sessionId) !== session) {
            try { channel?.destroy?.() } catch {}
            try { channel?.close?.() } catch {}
            reject(new Error('SSH session generation changed'))
            return
          }
          if (err || !channel) {
            reject(err instanceof Error ? err : new Error(err ? String(err) : 'Shell channel open failed'))
            return
          }
          resolve(channel)
        })
      } catch (err) {
        reject(err instanceof Error ? err : new Error(String(err)))
      }
    })
  }

  async openWorkspaceTerminal(
    transportId: string,
    connection: Connection,
    callbacks: SSHCallbacks,
  ): Promise<string | undefined> {
    const transport = this.sessions.get(transportId)
    if (!transport?.transportProfile || transport.transportProfile !== sshTransportProfile(connection)) return

    // Let the regular terminal path negotiate X11 when a display is available.
    const x11 = await resolveConnectionX11(connection, callbacks.signal)
    if (x11.useX11 || this.sessions.get(transportId) !== transport) return
    if (callbacks.signal?.aborted) throw new Error(SSH_CONNECTION_CANCELLED)
    callbacks.onProgress?.('shell')

    const generation = this.getSessionEpoch(transportId)
    const stream = await this.openWorkspaceTerminalChannel(transportId, generation, callbacks.signal)
    if (callbacks.signal?.aborted || this.sessions.get(transportId) !== transport) {
      disposeSshChannel(stream)
      if (callbacks.signal?.aborted) throw new Error(SSH_CONNECTION_CANCELLED)
      return
    }
    if (!stream) return

    const sessionId = uuidv4()
    this.bumpSessionEpoch(sessionId)
    this.sessions.set(sessionId, {
      id: sessionId,
      client: transport.client,
      stream,
      connectionId: connection.id,
      connectionName: connection.name,
      verifiedEndpoint: transport.verifiedEndpoint,
    })
    this.sharedTerminals.set(sessionId, { transportId, onClose: () => callbacks.onClose(sessionId) })
    const decoder = new TextDecoder('utf-8')
    const onData = (data: Buffer) => callbacks.onData(sessionId, decoder.decode(data, { stream: true }))
    const close = (error?: Error) => {
      if (this.sessions.get(sessionId)?.stream !== stream) return
      this.disconnect(sessionId)
      if (error) callbacks.onError(sessionId, error.message)
      else callbacks.onClose(sessionId)
    }
    stream.on('close', () => close())
    stream.on('end', () => close())
    stream.on('error', close)
    stream.on('data', onData)
    stream.stderr.on('data', onData)
    if (x11.x11Notice) callbacks.onNotice?.(sessionId, x11.x11Notice)
    return sessionId
  }

  private openWorkspaceTerminalChannel(
    transportId: string,
    generation: number,
    signal?: AbortSignal,
  ): Promise<ClientChannel | undefined> {
    return new Promise(resolve => {
      let settled = false
      const finish = (stream?: ClientChannel) => {
        if (settled) {
          disposeSshChannel(stream)
          return
        }
        settled = true
        clearTimeout(timeout)
        signal?.removeEventListener('abort', abort)
        resolve(stream)
      }
      const abort = () => finish()
      const timeout = setTimeout(abort, 15_000)
      signal?.addEventListener('abort', abort, { once: true })
      if (signal?.aborted) { abort(); return }
      void this.openShellChannel(transportId, generation, { cols: 80, rows: 24 }).then(finish, abort)
    })
  }

  /**
   * Open a non-PTY exec channel for a command selected by trusted main-process code.
   * This primitive is not exposed through renderer IPC. It verifies session generation
   * before and after channel creation and destroys a late stale channel.
   */
  openExecChannel(
    sessionId: string,
    command: string,
    generation: number,
    onOpened?: (channel: NodeJS.ReadWriteStream) => void,
  ): Promise<NodeJS.ReadWriteStream> {
    if (!command || typeof command !== 'string') return Promise.reject(new Error('Invalid exec command'))
    if (this.getSessionEpoch(sessionId) !== generation) return Promise.reject(new Error('SSH session generation changed'))
    const session = this.sessions.get(sessionId)
    if (!session?.client) return Promise.reject(new Error('SSH session not connected'))
    return new Promise((resolve, reject) => {
      if (this.getSessionEpoch(sessionId) !== generation || this.sessions.get(sessionId) !== session) {
        reject(new Error('SSH session generation changed'))
        return
      }
      try {
        session.client.exec(command, { pty: false }, (err, channel) => {
          if (this.getSessionEpoch(sessionId) !== generation || this.sessions.get(sessionId) !== session) {
            try { channel?.destroy?.() } catch {}
            try { channel?.close?.() } catch {}
            reject(new Error('SSH session generation changed'))
            return
          }
          if (err || !channel) {
            reject(err instanceof Error ? err : new Error(err ? String(err) : 'Exec channel open failed'))
            return
          }
          try {
            onOpened?.(channel)
          } catch (setupError) {
            try { channel.destroy?.() } catch {}
            try { channel.close?.() } catch {}
            reject(setupError instanceof Error ? setupError : new Error(String(setupError)))
            return
          }
          resolve(channel)
        })
      } catch (err) {
        reject(err instanceof Error ? err : new Error(String(err)))
      }
    })
  }

  /** Execute a trusted main-process command and reject if its session goes stale. */
  async executeSessionCommand(sessionId: string, command: string, generation: number, timeoutMs = 10000): Promise<string> {
    if (this.getSessionEpoch(sessionId) !== generation || !this.sessions.has(sessionId)) {
      throw new Error('SSH session generation changed')
    }
    const output = await this.sftpExec(sessionId, command, timeoutMs)
    if (this.getSessionEpoch(sessionId) !== generation || !this.sessions.has(sessionId)) {
      throw new Error('SSH session generation changed')
    }
    return output
  }

  /**
   * Non-PTY exec that returns stdout/stderr/exitCode. Used by the SSH tool runtime.
   * Rejects if the session generation changes before or after the command.
   */
  async executeSessionExec(
    sessionId: string,
    command: string,
    generation: number,
    timeoutMs = 30000,
    opts?: { stdin?: string },
  ): Promise<SessionExecResult> {
    const started = await this.beginSessionExec(sessionId, command, generation, timeoutMs, opts)
    return started.promise
  }

  /**
   * Start a cancellable non-PTY exec. Used for MCP background jobs.
   * `cancel` destroys the channel; the promise then rejects.
   */
  async beginSessionExec(
    sessionId: string,
    command: string,
    generation: number,
    timeoutMs = 30000,
    opts?: { stdin?: string },
  ): Promise<{ promise: Promise<SessionExecResult>; cancel: () => void }> {
    let channel: NodeJS.ReadWriteStream | undefined
    let collector: Promise<SessionExecResult> | undefined
    let cancelled = false
    const channelP = this.openExecChannel(sessionId, command, generation, (opened) => {
      if (cancelled) {
        try {
          if ('destroy' in opened && typeof opened.destroy === 'function') opened.destroy()
        } catch {}
        try {
          (opened as { close?: () => void }).close?.()
        } catch {}
        return
      }
      channel = opened
      collector = collectExecChannel(opened, timeoutMs, opts)
    })
    const promise = (async () => {
      const opened = await channelP
      if (cancelled) throw new Error('Exec cancelled')
      const result = await (collector ?? collectExecChannel(opened, timeoutMs, opts))
      if (this.getSessionEpoch(sessionId) !== generation || !this.sessions.has(sessionId)) {
        throw new Error('SSH session generation changed')
      }
      return result
    })()
    return {
      promise,
      cancel: () => {
        cancelled = true
        try {
          if (channel && 'destroy' in channel && typeof channel.destroy === 'function') channel.destroy()
        } catch {}
        try {
          (channel as { close?: () => void } | undefined)?.close?.()
        } catch {}
      },
    }
  }

  getSessionSnapshot(sessionId: string): SessionSnapshot | undefined {
    const session = this.sessions.get(sessionId)
    if (!session?.client) return undefined
    return {
      sessionId: session.id,
      connectionId: session.connectionId,
      connectionName: session.connectionName,
      generation: this.getSessionEpoch(sessionId),
      hasSftp: !!session.sftp,
      ...(session.verifiedEndpoint ? { verifiedEndpoint: session.verifiedEndpoint } : {}),
    }
  }

  listSessionSnapshots(): SessionSnapshot[] {
    const out: SessionSnapshot[] = []
    for (const session of this.sessions.values()) {
      if (!session.client) continue
      out.push({
        sessionId: session.id,
        connectionId: session.connectionId,
        connectionName: session.connectionName,
        generation: this.getSessionEpoch(session.id),
        hasSftp: !!session.sftp,
      })
    }
    return out
  }
  constructor(knownHosts?: KnownHostsStore) {
    this.knownHosts = knownHosts ?? new KnownHostsStore()
    this.connection = new ConnectionService({
      sessions: this.sessions,
      decoders: this.decoders,
      knownHosts: this.knownHosts,
      pendingHostKeys: this.pendingHostKeys,
      cleanupSession: (id) => this.cleanupSession(id),
      bumpSessionEpoch: (id) => this.bumpSessionEpoch(id),
      getSessionEpoch: (id) => this.getSessionEpoch(id),
    })
    this.sftp = new SftpSession((id) => this.sessions.get(id))
    this.transfers = new TransferRunner(
      (id) => this.sessions.get(id),
      {
        initSftp: (id) => this.sftp.initSftp(id),
        sftpReaddir: (id, p) => this.sftp.sftpReaddir(id, p),
        sftpExists: (id, p) => this.sftp.sftpExists(id, p),
        sftpMkdir: (id, p) => this.sftp.sftpMkdir(id, p),
      },
    )
  }

  private cleanupSession(sessionId: string) {
    for (const [terminalId, terminal] of this.sharedTerminals) {
      if (terminal.transportId !== sessionId) continue
      this.disconnect(terminalId)
      terminal.onClose()
    }
    // Main-process session integrations must drop resources before client is gone.
    this.notifySessionTeardown(sessionId)
    this.transfers.cancelTransfersForSession(sessionId)
    const decoder = this.decoders.get(sessionId)
    if (decoder) {
      decoder.decode(new Uint8Array(), { stream: false })
      this.decoders.delete(sessionId)
    }
    const session = this.sessions.get(sessionId)
    if (session?.sftp) {
      try {
        session.sftp.end()
      } catch {}
    }
    if (session?.localForwardServers) {
      closeLocalForwardServers(session.localForwardServers as any)
    }
    if (session?.remoteForwardHandles) {
      closeRemoteForwards(session.remoteForwardHandles)
    }
    if (session?.jumpClient) {
      try {
        session.jumpClient.end()
      } catch {}
    }
    destroyX11Sockets(session?.x11Sockets)
    this.sessions.delete(sessionId)
    this.sftp.clearInitPromise(sessionId)
    if (this.sharedTerminals.delete(sessionId)) disposeSshChannel(session?.stream)
  }

  async connect(connection: Connection, callbacks: SSHCallbacks): Promise<string> {
    return this.connection.connect(connection, callbacks)
  }

  disconnect(sessionId: string) {
    // Invalidate any in-flight client so late close/error is ignored
    this.bumpSessionEpoch(sessionId)
    const session = this.sessions.get(sessionId)
    if (session) {
      const shared = this.sharedTerminals.has(sessionId)
      this.cleanupSession(sessionId)
      if (shared) return
      try {
        session.client.end()
      } catch {}
    }
  }

  /**
   * Re-open SSH + shell under the same sessionId so the renderer keeps its
   * TerminalTab / SFTP state (in-place reconnect).
   */
  async reconnect(
    sessionId: string,
    connection: Connection,
    callbacks: SSHCallbacks,
  ): Promise<string> {
    if (this.sharedTerminals.has(sessionId)) this.disconnect(sessionId)
    return this.connection.reconnect(sessionId, connection, callbacks)
  }

  forceDisconnectAll() {
    this.transfers.cancelAll()

    for (const [sessionId, session] of [...this.sessions.entries()]) {
      if (!this.sessions.has(sessionId)) continue
      // Bump first so late close/error never notifies renderer
      this.bumpSessionEpoch(sessionId)
      // Unified path: local forwards (with sockets), jump, sftp, x11, decoder
      this.cleanupSession(sessionId)
      try {
        session.stream?.close()
      } catch {}
      try {
        session.client.destroy()
      } catch {}
    }
  }

  write(sessionId: string, data: string): boolean {
    const session = this.sessions.get(sessionId)
    if (session?.stream?.writable) {
      session.stream.write(data)
      return true
    }
    return false
  }

  /** Apply renderer backpressure to both sides of the interactive shell. */
  setOutputPaused(sessionId: string, paused: boolean): boolean {
    const stream = this.sessions.get(sessionId)?.stream
    if (!stream) return false
    if (paused) {
      stream.pause()
      stream.stderr.pause()
    } else {
      stream.resume()
      stream.stderr.resume()
    }
    return true
  }

  /**
   * Tear down a session that is no longer writable without bumping epoch,
   * so the renderer still receives the matching close/error from IPC.
   */
  discardDeadSession(sessionId: string): boolean {
    const session = this.sessions.get(sessionId)
    if (!session?.stream) return false
    const shared = this.sharedTerminals.has(sessionId)
    this.cleanupSession(sessionId)
    if (shared) return true
    try {
      session.stream.close()
    } catch {}
    try {
      session.client.destroy()
    } catch {}
    return true
  }

  resize(sessionId: string, cols: number, rows: number): boolean {
    const session = this.sessions.get(sessionId)
    if (session?.stream?.writable) {
      session.stream.setWindow(rows, cols, 0, 0)
      return true
    }
    return false
  }

  hasSession(sessionId: string): boolean {
    return this.sessions.has(sessionId)
  }

  measureLatency(sessionId: string): Promise<number> {
    return this.sftp.measureLatency(sessionId)
  }

  async initSftp(sessionId: string): Promise<void> {
    return this.sftp.initSftp(sessionId)
  }

  async sftpReaddir(sessionId: string, remotePath: string): Promise<FileEntry[]> {
    return this.sftp.sftpReaddir(sessionId, remotePath)
  }

  async sftpRealpath(sessionId: string, remotePath: string): Promise<string> {
    return this.sftp.sftpRealpath(sessionId, remotePath)
  }

  sftpExists(sessionId: string, remotePath: string, directoryOnly?: boolean): Promise<boolean> {
    return this.sftp.sftpExists(sessionId, remotePath, directoryOnly)
  }

  sftpDownload(
    sessionId: string,
    remotePath: string,
    localPath: string,
    transferId: string,
    onProgress: (transferred: number, total: number) => void,
    options?: SftpTransferOptions,
  ): Promise<void> {
    return this.transfers.sftpDownload(
      sessionId,
      remotePath,
      localPath,
      transferId,
      onProgress,
      options,
    )
  }

  sftpUpload(
    sessionId: string,
    localPath: string,
    remotePath: string,
    transferId: string,
    onProgress: (transferred: number, total: number) => void,
    options?: SftpTransferOptions,
  ): Promise<void> {
    return this.transfers.sftpUpload(
      sessionId,
      localPath,
      remotePath,
      transferId,
      onProgress,
      options,
    )
  }

  /** False when no active transfer (or directory job) knew the id. */
  cancelTransfer(transferId: string): boolean {
    return this.transfers.cancelTransfer(transferId)
  }

  async sftpExtractArchive(
    sessionId: string,
    remotePath: string,
    timeoutMs = 120000,
  ): Promise<string> {
    return this.sftp.sftpExtractArchive(sessionId, remotePath, timeoutMs)
  }

  async sftpReadFile(
    sessionId: string,
    remotePath: string,
    maxBytes = 5 * 1024 * 1024,
  ): Promise<string> {
    return this.sftp.sftpReadFile(sessionId, remotePath, maxBytes)
  }

  async sftpReadFileRange(
    sessionId: string,
    remotePath: string,
    offset: number,
    length: number,
  ): Promise<{ buffer: Buffer; size: number; eof: boolean }> {
    return this.sftp.sftpReadFileRange(sessionId, remotePath, offset, length)
  }

  sftpReadEditorSnapshot(sessionId: string, remotePath: string, maxBytes: number) {
    return this.sftp.sftpReadEditorSnapshot(sessionId, remotePath, maxBytes)
  }

  sftpSaveEditor(sessionId: string, remotePath: string, content: string, options: import('../../shared/types/sftp').SftpEditorSaveOptions, maxBytes: number) {
    return this.sftp.sftpSaveEditor(sessionId, remotePath, content, options, maxBytes)
  }

  async sftpWriteFile(
    sessionId: string,
    remotePath: string,
    content: string,
    maxBytes = 5 * 1024 * 1024,
  ): Promise<void> {
    return this.sftp.sftpWriteFile(sessionId, remotePath, content, maxBytes)
  }

  async sftpWriteBuffer(
    sessionId: string,
    remotePath: string,
    buffer: Buffer,
    maxBytes = 5 * 1024 * 1024,
    expected?: Buffer | null,
  ): Promise<void> {
    return this.sftp.sftpWriteBuffer(sessionId, remotePath, buffer, maxBytes, expected)
  }

  async sftpRename(sessionId: string, oldPath: string, newPath: string): Promise<void> {
    return this.sftp.sftpRename(sessionId, oldPath, newPath)
  }

  async sftpMkdir(sessionId: string, remotePath: string): Promise<void> {
    return this.sftp.sftpMkdir(sessionId, remotePath)
  }

  async sftpUnlink(sessionId: string, remotePath: string): Promise<void> {
    return this.sftp.sftpUnlink(sessionId, remotePath)
  }

  async sftpRmdir(sessionId: string, remotePath: string): Promise<void> {
    return this.sftp.sftpRmdir(sessionId, remotePath)
  }

  async sftpDelete(sessionId: string, remotePath: string, isDirectory: boolean): Promise<void> {
    return this.sftp.sftpDelete(sessionId, remotePath, isDirectory)
  }

  async sftpDownloadDirectory(
    sessionId: string,
    remotePath: string,
    localPath: string,
    transferId: string,
    onProgress: (
      transferred: number,
      total: number,
      stats?: DirTransferProgressStats,
    ) => void,
    options?: DirTransferOptions,
  ): Promise<DirTransferResult> {
    return this.transfers.sftpDownloadDirectory(
      sessionId,
      remotePath,
      localPath,
      transferId,
      onProgress,
      options,
    )
  }

  async sftpUploadDirectory(
    sessionId: string,
    localPath: string,
    remotePath: string,
    transferId: string,
    onProgress: (
      transferred: number,
      total: number,
      stats?: DirTransferProgressStats,
    ) => void,
    options?: DirTransferOptions,
  ): Promise<DirTransferResult> {
    return this.transfers.sftpUploadDirectory(
      sessionId,
      localPath,
      remotePath,
      transferId,
      onProgress,
      options,
    )
  }

  async sftpChmod(
    sessionId: string,
    remotePath: string,
    mode: string,
    recursive = false,
  ): Promise<void> {
    return this.sftp.sftpChmod(sessionId, remotePath, mode, recursive)
  }

  async sftpChown(
    sessionId: string,
    remotePath: string,
    owner: string,
    group?: string,
    recursive = false,
  ): Promise<void> {
    return this.sftp.sftpChown(sessionId, remotePath, owner, group, recursive)
  }

  async sftpStat(sessionId: string, remotePath: string): Promise<{
    mode: string
    size: number
    uid: number
    gid: number
    atime: number
    mtime: number
    owner: string
    group: string
    isDirectory: boolean
  }> {
    return this.sftp.sftpStat(sessionId, remotePath)
  }

  async sftpExec(sessionId: string, command: string, timeoutMs = 10000): Promise<string> {
    return this.sftp.sftpExec(sessionId, command, timeoutMs)
  }

  /** Raw exec (stdout, stderr, exit status) for callers that must show everything, e.g. batch commands. */
  execRaw(sessionId: string, command: string, timeoutMs = 10000): Promise<ExecOutput> {
    return this.sftp.execRaw(sessionId, command, timeoutMs)
  }

  getPendingHostKey(connectionId: string): PendingHostKey | undefined {
    return this.pendingHostKeys.get(connectionId)
  }

  async confirmHostKey(connectionId: string): Promise<string> {
    const pending = this.pendingHostKeys.get(connectionId)
    if (!pending) throw new Error(t('ssh.noPendingHostKey'))

    // Trust the endpoint that failed (jump or target), then retry under the same sessionId
    await this.knownHosts.updateHostKey(pending.host, pending.port, pending.keyBuffer)
    const { connection, callbacks, resumeSessionId } = pending
    this.pendingHostKeys.delete(connectionId)

    // Always resume with the failed attempt's sessionId:
    // - reconnect path: keeps TerminalTab / SFTP bound to the same id
    // - first connect: renderer adopts this id into a new tab (no orphan uuid)
    return this.reconnect(resumeSessionId, connection, callbacks)
  }

  rejectHostKey(connectionId: string): void {
    this.pendingHostKeys.delete(connectionId)
  }

  /** Expose for IPC: whether confirm is resuming an existing tab session */
  getPendingHostKeyResumeSessionId(connectionId: string): string | undefined {
    return this.pendingHostKeys.get(connectionId)?.resumeSessionId
  }
}
