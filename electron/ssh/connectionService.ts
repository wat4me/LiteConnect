import type { Client, ClientChannel } from 'ssh2'
import * as net from 'net'
import { createHash } from 'node:crypto'
import { v4 as uuidv4 } from 'uuid'
import { KnownHostsStore } from './trust/knownHosts'
import type { HostKeyRejectInfo } from './trust/hostKeyVerify'
import { closeLocalForwardServers, setupLocalForwards } from './localForwards'
import { setupDynamicForwards } from './dynamicForwards'
import { closeRemoteForwards, setupRemoteForwards, type RemoteForwardHandle } from './remoteForwards'
import { applySocketKeepalive, resolveSshKeepalive } from './keepalive'
import { clientCloseOutcome } from './connectLifecycle'
import {
  attachX11Forwarding,
  destroyX11Sockets,
  getX11Display,
  getX11Host,
  isX11ShellRequestError,
  probeX11Port,
} from './x11/x11'
import { loadSsh2 } from './loadSsh2'
import { resolveConnectionX11, recheckConnectionX11, type PreparedX11, type ResolvedConnectionX11 } from './connectionX11'
import { X11_AUTH_PROTOCOL } from './x11/x11Auth'
import { attachKeyboardInteractive, targetConnectConfig, jumpConnectConfig } from './connectionAuth'
import { disposeSshChannel, disposeSshClient } from './clientCleanup'
import { t } from '../i18n'
import type { Connection, PendingHostKey, Session, SSHCallbacks } from './types'
import { SSH_CONNECTION_CANCELLED } from '../../shared/sshConnectionProgress'
import { ConnectionLimiter } from './connectionLimiter'

export function sshTransportProfile(connection: Connection): string {
  return createHash('sha256').update(JSON.stringify([
    connection.id, connection.host, connection.port, connection.username,
    connection.password, connection.privateKey, connection.useAgent,
    connection.jumpHost, connection.jumpPort, connection.jumpUsername,
    connection.jumpPassword, connection.jumpPrivateKey, connection.keepaliveInterval,
    connection.localForwards, connection.remoteForwards, connection.dynamicForwards,
  ])).digest('hex')
}

export type ConnectionServiceDeps = {
  sessions: Map<string, Session>
  decoders: Map<string, TextDecoder>
  knownHosts: KnownHostsStore
  pendingHostKeys: Map<string, PendingHostKey>
  cleanupSession: (sessionId: string) => void
  /** Bump and return the next connection generation for this sessionId */
  bumpSessionEpoch: (sessionId: string) => number
  getSessionEpoch: (sessionId: string) => number
}

export class ConnectionService {
  private readonly reconnectLimiter = new ConnectionLimiter(2)
  private readonly pendingReconnects = new Map<string, { connectionId: string; promise: Promise<string> }>()

  constructor(private deps: ConnectionServiceDeps) {}

  async connect(connection: Connection, callbacks: SSHCallbacks): Promise<string> {
    const sessionId = uuidv4()
    const epoch = this.deps.bumpSessionEpoch(sessionId)
    return this.connectWithSessionId(sessionId, connection, callbacks, epoch)
  }

  async reconnect(
    sessionId: string,
    connection: Connection,
    callbacks: SSHCallbacks,
  ): Promise<string> {
    if (!sessionId || typeof sessionId !== 'string') {
      throw new Error('Invalid session id')
    }
    const pending = this.pendingReconnects.get(sessionId)
    if (pending) {
      if (pending.connectionId !== connection.id) throw new Error('Session belongs to a different connection')
      return pending.promise
    }

    const endpoint = `${connection.jumpHost || ''}:${connection.jumpPort || 22}/${connection.host}:${connection.port || 22}`
    const attempt = this.reconnectLimiter.run(endpoint, callbacks.signal, () => this.startReconnect(sessionId, connection, callbacks))
    this.pendingReconnects.set(sessionId, { connectionId: connection.id, promise: attempt })
    try {
      return await attempt
    } finally {
      if (this.pendingReconnects.get(sessionId)?.promise === attempt) {
        this.pendingReconnects.delete(sessionId)
      }
    }
  }

  private startReconnect(sessionId: string, connection: Connection, callbacks: SSHCallbacks): Promise<string> {
    // Invalidate the previous client/stream so late close/error never notifies.
    const epoch = this.deps.bumpSessionEpoch(sessionId)
    try {
      const existing = this.deps.sessions.get(sessionId)
      if (existing) {
        disposeSshChannel(existing.stream)
        disposeSshClient(existing.client)
        this.deps.cleanupSession(sessionId)
      } else {
        this.deps.cleanupSession(sessionId)
      }
    } catch {
      this.deps.cleanupSession(sessionId)
    }
    return this.connectWithSessionId(sessionId, connection, callbacks, epoch)
  }

  private connectWithSessionId(
    sessionId: string,
    connection: Connection,
    callbacks: SSHCallbacks,
    epoch: number,
  ): Promise<string> {
    if (callbacks.signal?.aborted) return Promise.reject(new Error(SSH_CONNECTION_CANCELLED))
    // Cold display startup and SSH authentication can proceed independently.
    // Consume a late rejection even if SSH fails before it needs the display.
    const x11 = callbacks.transportOnly
      ? Promise.resolve({ useX11: false })
      : resolveConnectionX11(connection, callbacks.signal)
    void x11.catch(() => {})
    return this.openConnection(sessionId, connection, callbacks, epoch, x11)
  }

  /** True if this openConnection attempt is still the live generation for the session. */
  private isLiveEpoch(sessionId: string, epoch: number): boolean {
    return this.deps.getSessionEpoch(sessionId) === epoch
  }

  private async openConnection(
    sessionId: string,
    connection: Connection,
    callbacks: SSHCallbacks,
    epoch: number,
    x11: Promise<ResolvedConnectionX11>,
  ): Promise<string> {
    const { Client } = await loadSsh2()
    const hasJump = !!(connection.jumpHost && connection.jumpHost.trim())
    const { sessions, decoders, knownHosts, pendingHostKeys, cleanupSession } = this.deps

    return new Promise((resolve, reject) => {
      const client = new Client()
      let settled = false
      let jumpClient: Client | undefined
      const x11Sockets = new Set<net.Socket>()

      const safeResolve = (value: string) => {
        if (settled) return
        settled = true
        callbacks.signal?.removeEventListener('abort', onAbort)
        resolve(value)
      }
      // Local forwards set up after client ready; cleaned on all abort paths
      let localForwardServers: ReturnType<typeof setupLocalForwards> | undefined
      let remoteForwardHandles: RemoteForwardHandle[] | undefined
      let jumpForwardTimeout: ReturnType<typeof setTimeout> | null = null
      let shellOpenTimeout: ReturnType<typeof setTimeout> | null = null
      let x11ProgressTimer: ReturnType<typeof setTimeout> | undefined
      const keepalive = resolveSshKeepalive(connection.keepaliveInterval)

      const abortPendingResources = () => {
        clearTimeout(x11ProgressTimer)
        if (shellOpenTimeout) { clearTimeout(shellOpenTimeout); shellOpenTimeout = null }
        if (jumpForwardTimeout) {
          clearTimeout(jumpForwardTimeout)
          jumpForwardTimeout = null
        }
        destroyX11Sockets(x11Sockets)
        closeLocalForwardServers(localForwardServers)
        localForwardServers = undefined
        closeRemoteForwards(remoteForwardHandles)
        remoteForwardHandles = undefined
        try {
          jumpClient?.end()
        } catch {}
      }

      const safeReject = (err: Error) => {
        if (settled) return
        settled = true
        callbacks.signal?.removeEventListener('abort', onAbort)
        abortPendingResources()
        try {
          client.end()
        } catch {}
        reject(err)
      }
      const onAbort = () => {
        safeReject(new Error(SSH_CONNECTION_CANCELLED))
        disposeSshClient(client)
        if (jumpClient) disposeSshClient(jumpClient)
      }
      callbacks.signal?.addEventListener('abort', onAbort, { once: true })
      if (callbacks.signal?.aborted) { onAbort(); return }
      const rejectStale = () => safeReject(new Error('SSH session generation changed'))

      let hostKeyError: string | null = null

      const rememberHostKeyReject = (info: HostKeyRejectInfo) => {
        if (settled || !this.isLiveEpoch(sessionId, epoch)) return
        hostKeyError = info.error
        pendingHostKeys.set(connection.id, {
          connectionId: connection.id,
          connection,
          keyBuffer: info.keyBuffer,
          fingerprint: info.fingerprint,
          existingFingerprint: info.existingFingerprint,
          callbacks,
          role: info.role,
          host: info.host,
          port: info.port,
          // Preserve sessionId so confirm can reconnect in-place (or adopt on first connect)
          resumeSessionId: sessionId,
        })
      }

      const targetAuth = attachKeyboardInteractive(client, 'target', connection.password || '', sessionId, callbacks)
      let targetFingerprint: string | undefined
      const targetConfig = (sock?: import('stream').Duplex) =>
        targetConnectConfig(connection, knownHosts, keepalive, rememberHostKeyReject, sock, fingerprint => { targetFingerprint = fingerprint })

      // Mutable: may drop X11 after SSH auth if local display dies during handshake
      let activeUseX11 = false
      let prepared: PreparedX11 | undefined

      client.on('ready', () => {
        if (settled) return
        if (!callbacks.transportOnly) callbacks.onProgress?.('shell')
        if (!this.isLiveEpoch(sessionId, epoch)) {
          try {
            client.end()
          } catch {}
          rejectStale()
          return
        }
        try {
          client.setNoDelay(true)
        } catch {}
        applySocketKeepalive(client, keepalive.keepaliveInterval)
        localForwardServers = [
          ...setupLocalForwards(client, connection, sessionId, callbacks),
          ...setupDynamicForwards(client, connection, sessionId, callbacks),
        ]
        remoteForwardHandles = setupRemoteForwards(client, connection, sessionId, callbacks)
        const session: Session = {
          id: sessionId,
          client,
          connectionId: connection.id,
          connectionName: connection.name,
          verifiedEndpoint: targetFingerprint ? {
            host: connection.host.trim(), port: connection.port || 22, username: connection.username, fingerprint: targetFingerprint,
          } : undefined,
          x11Sockets,
          jumpClient,
          localForwardServers,
          remoteForwardHandles,
        }
        if (callbacks.transportOnly) {
          session.transportProfile = sshTransportProfile(connection)
          sessions.set(sessionId, session)
          safeResolve(sessionId)
          return
        }

        const ptyOptions = {
          term: 'xterm-256color',
          cols: 80,
          rows: 24,
        }
        const startShellDeadline = () => {
          shellOpenTimeout = setTimeout(() => {
            shellOpenTimeout = null
            if (!this.isLiveEpoch(sessionId, epoch)) {
              abortPendingResources()
              try {
                client.destroy()
              } catch {}
              rejectStale()
              return
            }
            // closeLocalForwardServers destroys accepted sockets (not bare server.close)
            const message =
              'Shell open timeout: SSH authentication succeeded, but the server did not respond to the interactive shell request'
            callbacks.onError(sessionId, message)
            try {
              client.destroy()
            } catch {}
            // safeReject → abortPendingResources (forwards + jump + x11)
            safeReject(new Error(message))
          }, 15000)
        }
        let shellX11FallbackTried = false
        let activeX11Notice: string | undefined
        let shellOpenStarted = false

        const openShell = (withX11: boolean) => {
          if (settled || !this.isLiveEpoch(sessionId, epoch)) return
          try {
            if (withX11) client.shell(ptyOptions, { x11: prepared ? { cookie: prepared.auth.remoteCookie, protocol: X11_AUTH_PROTOCOL, screen: prepared.screen ?? 0 } : true }, handleShell)
            else client.shell(ptyOptions, handleShell)
          } catch (e: any) {
            if (shellOpenTimeout) {
              clearTimeout(shellOpenTimeout)
              shellOpenTimeout = null
            }
            try {
              client.end()
            } catch {}
            safeReject(new Error(`Shell error: ${e?.message || String(e)}`))
          }
        }

        /**
         * SSH auth can take several seconds. Re-check (and re-try auto-start) local X
         * right before requesting X11 so we never ask the remote when VcXsrv already died —
         * that used to surface only as "Unable to request X11" with no start-failure hint.
         */
        const ensureLocalXBeforeShell = async () => {
          let reportedX11Wait = false
          const onProgress = callbacks.onProgress
          if (onProgress) {
            // A ready display is usually reused immediately. Report X11 only
            // when the shell is actually waiting for display preparation.
            x11ProgressTimer = setTimeout(() => {
              if (settled || !this.isLiveEpoch(sessionId, epoch)) return
              reportedX11Wait = true
              onProgress('x11')
            }, 500)
          }
          const resolved = await x11.finally(() => clearTimeout(x11ProgressTimer))
          if (settled) return
          if (!this.isLiveEpoch(sessionId, epoch)) { rejectStale(); return }
          if (reportedX11Wait) onProgress?.('shell')
          startShellDeadline()
          activeUseX11 = resolved.useX11
          prepared = resolved.prepared
          activeX11Notice = resolved.x11Notice
          if (!activeUseX11) {
            openShell(false)
            return
          }
          attachX11Forwarding(client, sessionId, prepared?.connection ?? connection, callbacks, x11Sockets, prepared?.auth, prepared?.endpoint)
          const result = await recheckConnectionX11(connection, prepared)
          if (settled) return
          if (!this.isLiveEpoch(sessionId, epoch)) { rejectStale(); return }
          if (result.ready) {
            if (result.notice) activeX11Notice = result.notice
            openShell(true)
            return
          }
          activeUseX11 = false
          destroyX11Sockets(x11Sockets)
          activeX11Notice = result.notice
          openShell(false)
        }

        const handleShell = async (err: Error | undefined | null, stream: ClientChannel) => {
          if (shellOpenTimeout) {
            clearTimeout(shellOpenTimeout)
            shellOpenTimeout = null
          }
          if (settled || !this.isLiveEpoch(sessionId, epoch)) {
            try {
              stream?.close()
            } catch {}
            abortPendingResources()
            try {
              client.end()
            } catch {}
            rejectStale()
            return
          }
          if (err) {
            const msg = err.message || String(err)
            // Local X may be up, but remote sshd refused X11 on shell open → plain shell
            if (activeUseX11 && !shellX11FallbackTried && isX11ShellRequestError(msg)) {
              shellX11FallbackTried = true
              activeUseX11 = false
              destroyX11Sockets(x11Sockets)
              const x11Host = getX11Host(prepared?.connection ?? connection)
              const x11Port = 6000 + getX11Display(prepared?.connection ?? connection)
              const localXReady = prepared ? (await recheckConnectionX11(connection, prepared)).ready : await probeX11Port(x11Host, x11Port)
              if (settled || !this.isLiveEpoch(sessionId, epoch)) return
              const notice = localXReady
                ? t('x11.shellRejected', { detail: msg })
                : t('x11.shellRejectedLocalUnavailable', {
                    detail: msg,
                    host: x11Host,
                    port: x11Port,
                  })
              activeX11Notice = `\r\n\x1b[33m[LiteConnect] ${notice}\x1b[0m\r\n`
              shellOpenTimeout = setTimeout(() => {
                shellOpenTimeout = null
                if (!this.isLiveEpoch(sessionId, epoch)) {
                  abortPendingResources()
                  try {
                    client.destroy()
                  } catch {}
                  rejectStale()
                  return
                }
                const message =
                  'Shell open timeout: SSH authentication succeeded, but the server did not respond to the interactive shell request'
                callbacks.onError(sessionId, message)
                try {
                  client.destroy()
                } catch {}
                safeReject(new Error(message))
              }, 15000)
              openShell(false)
              return
            }
            try {
              client.end()
            } catch {}
            // safeReject → abortPendingResources (forwards + jump + x11)
            safeReject(new Error(`Shell error: ${msg}`))
            return
          }

          session.stream = stream
          sessions.set(sessionId, session)

          const decoder = new TextDecoder('utf-8', { fatal: false })
          decoders.set(sessionId, decoder)
          stream.on('data', (data: Buffer) => {
            if (!this.isLiveEpoch(sessionId, epoch)) return
            const decoded = decoder.decode(data, { stream: true })
            callbacks.onData(sessionId, decoded)
          })

          const dropLiveShell = (reason?: string) => {
            if (!this.isLiveEpoch(sessionId, epoch)) return
            const current = sessions.get(sessionId)
            if (current && current.stream !== stream) return
            if (!sessions.has(sessionId)) return
            cleanupSession(sessionId)
            try {
              client.end()
            } catch {}
            try {
              jumpClient?.end()
            } catch {}
            if (reason) callbacks.onError(sessionId, reason)
            else callbacks.onClose(sessionId)
          }

          stream.on('close', () => dropLiveShell())
          stream.on('end', () => dropLiveShell())
          stream.on('error', (streamErr: Error) => {
            dropLiveShell(streamErr?.message || 'Shell error')
          })

          stream.stderr.on('data', (data: Buffer) => {
            if (!this.isLiveEpoch(sessionId, epoch)) return
            const decoded = decoder.decode(data, { stream: true })
            callbacks.onData(sessionId, decoded)
          })

          if (activeX11Notice) {
            if (callbacks.onNotice) callbacks.onNotice(sessionId, activeX11Notice)
            else callbacks.onData(sessionId, activeX11Notice)
          }
          if (hasJump) {
            callbacks.onData(
              sessionId,
              `\r\n\x1b[32m[LiteConnect] ${t('ssh.jumpConnected', {
                jumpHost: connection.jumpHost!,
                jumpPort: connection.jumpPort || 22,
                host: connection.host,
              })}\x1b[0m\r\n`,
            )
          }

          safeResolve(sessionId)
        }

        if (shellOpenStarted) return
        shellOpenStarted = true
        // Defer shell open until local X is re-verified (async)
        void ensureLocalXBeforeShell().catch((e: any) => {
          if (shellOpenTimeout) {
            clearTimeout(shellOpenTimeout)
            shellOpenTimeout = null
          }
          try {
            client.end()
          } catch {}
          safeReject(new Error(`Shell error: ${e?.message || String(e)}`))
        })
      })

      client.on('error', (err) => {
        if (!this.isLiveEpoch(sessionId, epoch)) {
          abortPendingResources()
          rejectStale()
          return
        }
        const current = sessions.get(sessionId)
        if (current && current.client !== client) {
          abortPendingResources()
          rejectStale()
          return
        }
        // Session registered → cleanupSession owns local forwards / jump / x11 / sftp
        if (sessions.has(sessionId)) {
          cleanupSession(sessionId)
        } else {
          abortPendingResources()
        }
        const errorMsg = hostKeyError || err.message
        callbacks.onError(sessionId, errorMsg)
        safeReject(new Error(`Connection error: ${errorMsg}`))
      })

      client.on('close', () => {
        if (!this.isLiveEpoch(sessionId, epoch)) {
          abortPendingResources()
          rejectStale()
          return
        }
        const current = sessions.get(sessionId)
        if (current && current.client !== client) {
          abortPendingResources()
          rejectStale()
          return
        }
        const outcome = clientCloseOutcome({
          hasSession: sessions.has(sessionId),
          settled,
        })
        if (outcome === 'notify-close') {
          cleanupSession(sessionId)
          callbacks.onClose(sessionId)
          return
        }
        abortPendingResources()
        if (outcome === 'reject-handshake') {
          safeReject(new Error('Connection closed'))
        }
      })

      if (!hasJump) {
        callbacks.onProgress?.('connecting')
        targetAuth.start()
        client.connect(targetConfig())
        return
      }

      jumpClient = new Client()
      const jumpAuth = attachKeyboardInteractive(
        jumpClient, 'jump', connection.jumpPassword || connection.password || '', sessionId, callbacks,
      )
      callbacks.onProgress?.('jump')
      jumpAuth.start()
      jumpClient
        .on('ready', () => {
          if (settled) return
          if (!this.isLiveEpoch(sessionId, epoch)) {
            try {
              jumpClient?.end()
            } catch {}
            rejectStale()
            return
          }
          try {
            jumpClient!.setNoDelay(true)
          } catch {}
          applySocketKeepalive(jumpClient!, keepalive.keepaliveInterval)
          if (jumpForwardTimeout) clearTimeout(jumpForwardTimeout)
          jumpForwardTimeout = setTimeout(() => {
            jumpForwardTimeout = null
            try {
              jumpClient?.end()
            } catch {}
            try {
              client.end()
            } catch {}
            safeReject(new Error('Jump host forward timeout'))
          }, 20000)
          jumpClient!.forwardOut(
            '127.0.0.1',
            0,
            connection.host,
            connection.port || 22,
            (err, stream) => {
              if (jumpForwardTimeout) {
                clearTimeout(jumpForwardTimeout)
                jumpForwardTimeout = null
              }
              if (err) {
                try {
                  jumpClient?.end()
                } catch {}
                try {
                  client.end()
                } catch {}
                if (this.isLiveEpoch(sessionId, epoch)) {
                  cleanupSession(sessionId)
                }
                safeReject(new Error(`Jump host forward failed: ${err.message}`))
                return
              }
              if (!this.isLiveEpoch(sessionId, epoch)) {
                try {
                  stream.close()
                } catch {}
                try {
                  jumpClient?.end()
                } catch {}
                rejectStale()
                return
              }
              if (settled) { stream.close(); return }
              callbacks.onProgress?.('connecting')
              targetAuth.start()
              client.connect(targetConfig(stream))
            },
          )
        })
        .on('error', (err) => {
          if (!this.isLiveEpoch(sessionId, epoch)) {
            rejectStale()
            return
          }
          try {
            client.end()
          } catch {}
          cleanupSession(sessionId)
          const errorMsg = hostKeyError || err.message
          safeReject(new Error(`Jump host error: ${errorMsg}`))
        })
        .on('close', () => {
          if (!this.isLiveEpoch(sessionId, epoch)) {
            rejectStale()
            return
          }
          if (!settled) {
            try {
              client.end()
            } catch {}
            safeReject(new Error('Jump host connection closed'))
            return
          }
          const current = sessions.get(sessionId)
          if (current && current.jumpClient && current.jumpClient !== jumpClient) return
          if (!sessions.has(sessionId)) return
          cleanupSession(sessionId)
          try {
            client.end()
          } catch {}
          callbacks.onClose(sessionId)
        })
        .connect(jumpConnectConfig(connection, knownHosts, keepalive, rememberHostKeyReject))
    })
  }
}
