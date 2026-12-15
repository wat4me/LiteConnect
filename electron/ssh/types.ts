import type { Client, ClientChannel, SFTPWrapper } from 'ssh2'
import type * as net from 'net'
import type { SshConnectProfile } from '../../shared/types/connection'

export type VerifiedSshEndpoint = { host: string; port: number; username: string; fingerprint: string }
import type { TransferConflictStrategy } from '../../shared/types/sftp'
import type { SshConnectionStage } from '../../shared/sshConnectionProgress'

export type Connection = SshConnectProfile
export type { SshConnectProfile } from '../../shared/types/connection'
export type { FileEntry, TransferConflictStrategy } from '../../shared/types/sftp'

export interface Session {
  id: string
  client: Client
  stream?: ClientChannel
  transportProfile?: string
  verifiedEndpoint?: VerifiedSshEndpoint
  connectionId: string
  connectionName: string
  sftp?: SFTPWrapper
  x11Sockets?: Set<net.Socket>
  /** Bastion client when using jump host */
  jumpClient?: Client
  localForwardServers?: net.Server[]
  remoteForwardHandles?: Array<{ close: () => void }>
}

/** Channel operations used by the MCP interactive terminal. */
export type McpShellChannel = NodeJS.ReadWriteStream & {
  setWindow?: (rows: number, cols: number, height: number, width: number) => void
  close?: () => void
  destroy?: () => void
}

export type KeyboardInteractiveRequest = {
  requestId: string
  sessionId: string
  name: string
  instructions: string
  prompts: Array<{ prompt: string; echo: boolean }>
  role: 'target' | 'jump'
}

export interface SSHCallbacks {
  signal?: AbortSignal
  /** Authenticate without opening a login shell, for tools which open their own channels. */
  transportOnly?: boolean
  onProgress?: (stage: SshConnectionStage) => void
  onData: (sessionId: string, data: string) => void
  /** Connection-status notices that must survive initial terminal mount timing. */
  onNotice?: (sessionId: string, message: string) => void
  onClose: (sessionId: string) => void
  onError: (sessionId: string, error: string) => void
  onKeyboardInteractive?: (req: KeyboardInteractiveRequest) => Promise<string[] | null>
}

/** Public snapshot for main-process integrations (MCP / monitor). No secrets. */
export type SessionSnapshot = {
  sessionId: string
  connectionId: string
  connectionName: string
  generation: number
  hasSftp: boolean
  verifiedEndpoint?: VerifiedSshEndpoint
}

export interface ActiveTransfer {
  sessionId: string
  /** Single-file stream; absent for directory parent jobs */
  readStream?: import('stream').Readable
  writeStream?: import('stream').Writable
  cancelled: boolean
  /** When true, partial local/remote files are kept for resume */
  keepPartial?: boolean
  /** Directory job: child transfer ids to cancel together */
  childIds?: Set<string>
  abortPending?: () => void
}

/** On single-file failure during directory transfer */
export type DirFailPolicy = 'continue' | 'stop'

export interface SftpTransferOptions {
  expectedDigest?: string | null
  /** Resume from existing partial file when sizes allow */
  resume?: boolean
  /** On cancel / error keep partial for later resume (default true when resume enabled) */
  keepPartial?: boolean
  /**
   * Cooperative cancel for directory child transfers.
   * Checked before creating streams (after async stat) so late callbacks cannot escape parent cancel.
   */
  isCancelled?: () => boolean
}

export interface DirTransferOptions {
  conflict?: TransferConflictStrategy
  /** Called immediately before an existing file is written, never for a merged directory. */
  onFileConflict?: (localPath: string, remotePath: string, signal: AbortSignal) => Promise<TransferConflictStrategy>
  /** Concurrent file transfers (default 3, clamp 1–8) */
  concurrency?: number
  /** continue = record failure and proceed; stop = abort remaining (default) */
  failPolicy?: DirFailPolicy
}

export interface DirTransferProgressStats {
  completedFiles: number
  failedFiles: number
  totalFiles: number
  phase?: 'scanning' | 'preparing' | 'transferring'
  preparedDirs?: number
  totalDirs?: number
}

/** Outcome of a directory upload/download (not cancelled / not hard-fail). */
export interface DirTransferResult {
  status: 'completed' | 'partial'
  stats: DirTransferProgressStats
}

export interface HostKeyVerifyResult {
  accepted: boolean
  fingerprint: string
  error?: string
}

export type HostKeyVerifier = (key: Buffer, fingerprint: string) => boolean | Promise<boolean>

/** Which SSH endpoint failed host-key verification */
export type HostKeyRole = 'target' | 'jump'

export interface PendingHostKey {
  connectionId: string
  connection: Connection
  keyBuffer: Buffer
  fingerprint: string
  existingFingerprint: string
  callbacks: SSHCallbacks
  role: HostKeyRole
  /** Host/port of the endpoint that failed (jump or target) */
  host: string
  port: number
  /**
   * Session id used by the failed connect/reconnect attempt.
   * Confirm retries under this id so reconnect keeps the tab's sessionId
   * and initial connect can still adopt a single known id.
   */
  resumeSessionId: string
}
