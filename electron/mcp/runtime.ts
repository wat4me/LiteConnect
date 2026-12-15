import { createHash } from 'node:crypto'
import { t } from '../i18n'
import { MCP_MAX_TRANSFER_BYTES, MCP_MAX_WRITE_FILE_BYTES } from '../../shared/mcp/limits'
import { decideCommandPolicy, policyErrorMessage } from '../../shared/mcp/policy'
import { classifyCommand } from '../../shared/mcp/classify'
import { SSH_MCP_TOOLS } from '../../shared/mcp/tools'
import type {
  ApprovalMode,
  CommandClass,
  CommandClassification,
  SshMcpErrorPayload,
  SshMcpToolDefinition,
  SshMcpToolErrorCode,
  SshMcpToolResult,
} from '../../shared/mcp/types'
import { isSshMcpToolName } from '../../shared/mcp/types'
import { isValidUUID } from '../utils/validation'
import { McpJobStore } from './execJobs'
import { PtySessionStore } from './ptySessions'
import type { FileApproval, UploadApproval, McpCallOptions, SshMcpRuntimeOptions, SshMcpSessionPort } from './ports'
import { mapThrown, toolError } from './errors'
import { resultError, resultOk, type McpRuntimeHost } from './runtimeHost'
import {
  connectSaved,
  disconnectSessions,
  getMetrics,
  listConnections,
  listGroups,
  listSessions,
  saveConnection,
} from './tools/sessions'
import { cancelJob, execCommand, getJob, runForegroundExec, startJob } from './tools/exec'
import {
  downloadFile,
  editFileTool,
  listDir,
  readFileTool,
  statPath,
  tailFile,
  uploadFile,
  writeFileTool,
} from './tools/sftp'
import { globTool, grepTool } from './tools/search'
import { ptyClose, ptyOpen, ptyRead, ptyResize, ptyWrite } from './tools/pty'
import { serviceControl } from './tools/service'
import { DIRECTORY_APPROVAL_MISMATCH_EXIT, DIRECTORY_APPROVAL_READY, directoryApprovalCommand, directoryRule, type DirectoryOperation } from './directoryApprovals'
import { clampTimeout, requireRemotePath } from './args'

export class SshMcpRuntime {
  private readonly ssh: SshMcpSessionPort
  private readonly connections: SshMcpRuntimeOptions['connections']
  private readonly metrics?: SshMcpRuntimeOptions['metrics']
  private readonly approvalMode: ApprovalMode
  private readonly getApprovalMode?: () => ApprovalMode
  private readonly requestApproval?: SshMcpRuntimeOptions['requestApproval']
  private readonly getDownloadSettings?: SshMcpRuntimeOptions['getDownloadSettings']
  private readonly directoryApprovals?: SshMcpRuntimeOptions['directoryApprovals']
  private readonly jobs = new McpJobStore()
  private readonly ptys: PtySessionStore
  private readonly lastToolAt = new Map<string, number>()
  private readonly unsubTeardown?: () => void
  private disposed = false

  constructor(opts: SshMcpRuntimeOptions) {
    this.ssh = opts.ssh
    this.connections = opts.connections
    this.metrics = opts.metrics
    this.approvalMode = opts.approvalMode ?? 'deny-destructive'
    this.getApprovalMode = opts.getApprovalMode
    this.requestApproval = opts.requestApproval
    this.getDownloadSettings = opts.getDownloadSettings
    this.directoryApprovals = opts.directoryApprovals
    this.ptys = new PtySessionStore(async (sessionId, generation, shellOpts) => {
      this.assertGeneration(sessionId, generation)
      const channel = await this.ssh.openShellChannel(sessionId, generation, shellOpts)
      try {
        this.assertGeneration(sessionId, generation)
        return channel
      } catch (error) {
        try { channel.destroy?.() } catch {}
        throw error
      }
    })
    this.unsubTeardown = opts.ssh.onSessionTeardown?.((sessionId) => {
      this.jobs.cancelForSession(sessionId)
      this.ptys.closeForSession(sessionId)
    })
  }

  listTools(): SshMcpToolDefinition[] {
    return SSH_MCP_TOOLS
  }

  /** Trusted local context, separate from remote session facts and tool arguments. */
  getLocalEnvironment() {
    return { platform: process.platform, defaultDownloadDirectory: this.getDownloadSettings?.().directory }
  }

  listJobs() {
    return this.jobs.list().map(job => this.jobs.summary(job))
  }

  onJobsChanged(listener: () => void): () => void {
    return this.jobs.onChanged(listener)
  }

  onJobSettled(listener: (job: import('../../shared/mcp/types').SshMcpJobResult) => void) {
    return this.jobs.onSettled(listener)
  }

  getJobResult(jobId: string) {
    const job = this.jobs.get(jobId)
    return job ? this.jobs.detail(job) : undefined
  }

  getSessionSnapshot(sessionId: string) {
    return this.disposed ? undefined : this.ssh.getSessionSnapshot(sessionId)
  }

  listDirectoryApprovals() {
    return this.directoryApprovals?.list() ?? []
  }

  revokeDirectoryApproval(id: string) {
    this.directoryApprovals?.revoke(id)
  }

  async prepareDirectoryApproval(target: { sessionId: string; generation: number }, operation: DirectoryOperation, signal: AbortSignal) {
    const store = this.directoryApprovals
    const session = this.getSessionSnapshot(target.sessionId)
    if (!store || !session || session.generation !== target.generation) return undefined
    const rule = directoryRule(session, operation.parent)
    if (!rule) return undefined
    try {
      const probe = await runForegroundExec(this.host(), session, directoryApprovalCommand(operation, true), { class: 'read-only' }, 3000, undefined, signal)
      if (probe.exitCode !== 0 || probe.stdout.trim() !== DIRECTORY_APPROVAL_READY) return undefined
      return { rule, active: store.has(rule.id) }
    } catch {
      return undefined
    }
  }

  /** Internal only. A tool caller cannot pass a saved rule or generated shell program. */
  async runDirectoryApproval(
    target: { sessionId: string; generation: number }, operation: DirectoryOperation, ruleId: string,
    save: boolean, timeoutMs: unknown, signal: AbortSignal,
  ): Promise<SshMcpToolResult> {
    const session = this.getSessionSnapshot(target.sessionId)
    const rule = session && directoryRule(session, operation.parent)
    const store = this.directoryApprovals
    if (!session || session.generation !== target.generation || rule?.id !== ruleId || !store) {
      return this.error('SESSION_STALE', 'The SSH endpoint covered by this directory approval changed')
    }
    signal.throwIfAborted()
    if (!save && !store.has(rule.id)) return this.error('APPROVAL_REQUIRED', 'The directory approval was revoked. Ask again before executing.')
    if (save) store.save(rule)
    const result = await runForegroundExec(this.host(), session, directoryApprovalCommand(operation, false), { class: 'safe' }, clampTimeout(timeoutMs), undefined, signal)
    if (result.exitCode === DIRECTORY_APPROVAL_MISMATCH_EXIT) {
      return this.error('INVALID_PATH', 'The remote path no longer matches the approved directory. No directory was created.')
    }
    return this.ok(result)
  }

  listSessionsForConnection(connectionId: string): string[] {
    if (this.disposed) return []
    return this.ssh.listSessionSnapshots().filter(snap => snap.connectionId === connectionId).map(snap => snap.sessionId)
  }

  /** Register an AI-scheduled job so job tools and task lists see it before it starts. */
  registerScheduledJob(input: {
    jobId: string
    sessionId: string
    connectionId?: string
    connectionName?: string
    command: string
    class: CommandClass
    dueAt: number
    note?: string
    cancel: () => void
  }) {
    this.assertActive()
    return this.jobs.summary(this.jobs.createScheduled(input))
  }

  setScheduledJobAwaiting(jobId: string, waiting: boolean) {
    if (!this.disposed) this.jobs.setAwaitingConnection(jobId, waiting)
  }

  /** Start a registered scheduled job on an open session of its connection; the job id is preserved. */
  async startScheduledJob(jobId: string, sessionId: string, input: { command: string; jobTimeoutMs: number; stdin?: string }) {
    this.assertActive()
    const snap = this.ssh.getSessionSnapshot(sessionId)
    if (!snap) throw toolError('SESSION_NOT_FOUND', 'No open SSH session for the scheduled job')
    await readyCommandClassifier()
    const classification = classifyCommand(input.command)
    // Approval was decided when the job was scheduled; only policy-denied commands stop here.
    const denied = await this.ensureCommandAllowed(classification, sessionId, input.command, 'auto')
    if (denied) {
      const payload = denied.structuredContent as SshMcpErrorPayload
      throw toolError(payload.code, payload.message)
    }
    const target = { sessionId: snap.sessionId, generation: snap.generation, connectionId: snap.connectionId, connectionName: snap.connectionName }
    return startJob(this.host(), target, input.command, classification, input.jobTimeoutMs, input.stdin, jobId)
  }

  /** Settle a scheduled job that could not start, so its failure reaches the conversation. */
  failScheduledJob(jobId: string, message: string) {
    if (!this.disposed) this.jobs.finish(jobId, 'failed', undefined, message)
  }

  cancelJob(jobId: string) {
    if (!this.disposed) this.jobs.cancel(jobId)
  }

  getPtySessionId(ptyId: string) { return this.ptys.list().find(pty => pty.ptyId === ptyId)?.sessionId }

  hasSession(sessionId: string) { return !this.disposed && Boolean(this.ssh.getSessionSnapshot(sessionId)) }

  /** Release owned tools and observers; interactive SSH connections belong to SSHManager. */
  dispose(): void {
    if (this.disposed) return
    this.disposed = true
    try { this.unsubTeardown?.() } catch (error) {
      console.warn('[MCP] Failed to unsubscribe session teardown:', error)
    }
    this.jobs.dispose()
    this.ptys.dispose()
    this.lastToolAt.clear()
  }

  // This snapshot stays in the main process. It never comes from model arguments.
  async captureFileApproval(input: Record<string, unknown>): Promise<FileApproval> {
    const { sessionId, generation } = this.requireSession(input.sessionId)
    const path = requireRemotePath(input.path)
    return this.withSftp(sessionId, generation, async () => {
      let size: number
      try {
        size = (await this.ssh.sftpStat(sessionId, path)).size
      } catch (error) {
        if (Number((error as NodeJS.ErrnoException).code) === 2) return { sessionId, generation, path, bytes: null }
        throw error
      }
      if (size > MCP_MAX_WRITE_FILE_BYTES) throw new Error(t('sftp.cannotPreview'))
      const read = await this.ssh.sftpReadFileRange(sessionId, path, 0, MCP_MAX_WRITE_FILE_BYTES)
      if (!read.eof || read.buffer.length !== size || read.size !== size) throw new Error(t('sftp.cannotPreview'))
      return { sessionId, generation, path, bytes: read.buffer }
    })
  }

  async captureUploadApproval(input: Record<string, unknown>, signal: AbortSignal): Promise<UploadApproval> {
    const { sessionId, generation } = this.requireSession(input.sessionId)
    const path = requireRemotePath(input.remotePath)
    return this.withSftp(sessionId, generation, async () => {
      let size: number
      try {
        size = (await this.ssh.sftpStat(sessionId, path)).size
      } catch (error) {
        if (Number((error as NodeJS.ErrnoException).code) === 2) return { sessionId, generation, path, digest: null }
        throw error
      }
      if (!Number.isSafeInteger(size) || size < 0 || size > MCP_MAX_TRANSFER_BYTES) throw new Error(t('sftp.cannotPreview'))
      const hash = createHash('sha256')
      for (let offset = 0; offset < size;) {
        signal.throwIfAborted()
        const read = await this.ssh.sftpReadFileRange(sessionId, path, offset, Math.min(size - offset, 1024 * 1024))
        if (!read.buffer.length || read.size !== size) throw new Error(t('sftp.cannotPreview'))
        hash.update(read.buffer)
        offset += read.buffer.length
      }
      return { sessionId, generation, path, digest: hash.digest('hex') }
    })
  }

  async call(
    name: unknown,
    args: unknown,
    opts?: McpCallOptions,
  ): Promise<SshMcpToolResult> {
    if (this.disposed) return this.error('TOOL_FAILED', 'MCP runtime disposed')
    if (!isSshMcpToolName(name)) {
      return this.error('UNKNOWN_TOOL', `Unknown tool: ${String(name)}`)
    }
    const input = args && typeof args === 'object' && !Array.isArray(args) ? (args as Record<string, unknown>) : {}
    const approvalMode = opts?.approvalMode ?? this.getApprovalMode?.() ?? this.approvalMode
    const host = this.host()
    try {
      const approval = opts?.fileApproval
      if (approval) {
        if (input.sessionId !== approval.sessionId || requireRemotePath(input.path) !== approval.path) {
          return this.error('TOOL_FAILED', t('sftp.changedBeforeSave'))
        }
        this.assertGeneration(approval.sessionId, approval.generation)
      }
      switch (name) {
        case 'list_connections':
          return this.ok(listConnections(host))
        case 'list_groups':
          return this.ok(listGroups(host))
        case 'list_sessions':
          return this.ok(listSessions(host))
        case 'connect':
          return await connectSaved(host, input)
        case 'save_connection':
          return await saveConnection(host, input)
        case 'disconnect':
          return disconnectSessions(host, input)
        case 'exec':
          await readyCommandClassifier()
          return await execCommand(host, input, approvalMode, opts?.signal, opts?.expectedExecSession)
        case 'list_jobs':
          return this.ok({ jobs: this.jobs.list().map((j) => this.jobs.summary(j)) })
        case 'get_job':
          return getJob(host, input)
        case 'cancel_job':
          return cancelJob(host, input)
        case 'read_file':
          return await readFileTool(host, input)
        case 'grep':
          return await grepTool(host, input)
        case 'glob':
          return await globTool(host, input)
        case 'write_file':
          return await writeFileTool(host, input, approval?.bytes)
        case 'edit_file':
          return await editFileTool(host, input, approval?.bytes)
        case 'download_file':
          return await downloadFile(host, input, opts)
        case 'upload_file':
          if (opts?.uploadApproval) {
            const target = opts.uploadApproval
            if (input.sessionId !== target.sessionId || requireRemotePath(input.remotePath) !== target.path) {
              return this.error('TOOL_FAILED', t('sftp.changedBeforeSave'))
            }
            this.assertGeneration(target.sessionId, target.generation)
          }
          return await uploadFile(host, input, opts)
        case 'list_dir':
          return await listDir(host, input)
        case 'stat_path':
          return await statPath(host, input)
        case 'tail_file':
          return await tailFile(host, input)
        case 'service_control':
          await readyCommandClassifier()
          return await serviceControl(host, input, approvalMode)
        case 'pty_open':
          return await ptyOpen(host, input)
        case 'pty_write':
          return ptyWrite(host, input)
        case 'pty_read':
          return await ptyRead(host, input)
        case 'pty_resize':
          return ptyResize(host, input)
        case 'pty_close':
          return ptyClose(host, input)
        case 'pty_list':
          return this.ok({ ptys: this.ptys.list() })
        case 'get_metrics':
          return getMetrics(host, input)
        default:
          return this.error('UNKNOWN_TOOL', `Unknown tool: ${name}`)
      }
    } catch (err) {
      const mapped = mapThrown(err)
      if (mapped) return this.error(mapped.code, mapped.message)
      const message = err instanceof Error ? err.message : String(err)
      return this.error('TOOL_FAILED', message)
    }
  }

  private host(): McpRuntimeHost {
    const host: McpRuntimeHost = {
      ssh: this.ssh,
      connections: this.connections,
      metrics: this.metrics,
      jobs: this.jobs,
      ptys: this.ptys,
      lastToolAt: this.lastToolAt,
      approvalMode: this.approvalMode,
      requestApproval: this.requestApproval,
      ok: (data) => this.ok(data),
      error: (code, message, cls) => this.error(code, message, cls),
      touch: (sessionId) => this.touch(sessionId),
      requireSession: (sessionId) => this.requireSession(sessionId),
      assertGeneration: (sessionId, generation) => this.assertGeneration(sessionId, generation),
      withSftp: (sessionId, generation, fn) => this.withSftp(sessionId, generation, fn),
      ensureCommandAllowed: (classification, sessionId, command, approvalMode) =>
        this.ensureCommandAllowed(classification, sessionId, command, approvalMode),
      runForegroundExec: (target, command, classification, timeoutMs, stdin, signal) =>
        runForegroundExec(host, target, command, classification, timeoutMs, stdin, signal),
    }
    return host
  }

  private async ensureCommandAllowed(
    classification: CommandClassification,
    sessionId: string,
    command: string,
    approvalMode = this.approvalMode,
  ): Promise<SshMcpToolResult | null> {
    let decision = decideCommandPolicy(classification, approvalMode)
    if (!decision.allow && decision.code === 'APPROVAL_REQUIRED') {
      if (this.requestApproval) {
        const approved = await this.requestApproval({
          tool: 'exec',
          sessionId,
          command,
          class: classification.class,
          reason: classification.reason,
        })
        this.assertActive()
        if (!approved) {
          return this.error('DESTRUCTIVE_DENIED', 'User denied the command', classification.class)
        }
        decision = { allow: true }
      } else {
        return this.error(
          'APPROVAL_REQUIRED',
          policyErrorMessage('APPROVAL_REQUIRED', classification.reason, classification.class),
          classification.class,
        )
      }
    }
    if (!decision.allow) {
      return this.error(decision.code, policyErrorMessage(decision.code, classification.reason, classification.class), classification.class)
    }
    return null
  }

  private async withSftp<T>(sessionId: string, generation: number, fn: () => Promise<T>): Promise<T> {
    this.assertGeneration(sessionId, generation)
    await this.ssh.initSftp(sessionId)
    this.assertGeneration(sessionId, generation)
    const result = await fn()
    this.assertGeneration(sessionId, generation)
    return result
  }

  private requireSession(sessionId: unknown): { sessionId: string; generation: number } {
    this.assertActive()
    if (typeof sessionId !== 'string' || !isValidUUID(sessionId)) {
      throw toolError('INVALID_SESSION_ID', 'sessionId must be a UUID of an open SSH session')
    }
    const snap = this.ssh.getSessionSnapshot(sessionId)
    if (!snap) {
      throw toolError('SESSION_NOT_FOUND', 'No open SSH session with that id')
    }
    return { sessionId: snap.sessionId, generation: snap.generation }
  }

  private assertGeneration(sessionId: string, generation: number) {
    this.assertActive()
    if (this.ssh.getSessionGeneration(sessionId) !== generation || !this.ssh.getSessionSnapshot(sessionId)) {
      throw toolError('SESSION_STALE', 'SSH session generation changed')
    }
  }

  private touch(sessionId: string) {
    if (!this.disposed) this.lastToolAt.set(sessionId, Date.now())
  }

  private assertActive() {
    if (this.disposed) throw toolError('TOOL_FAILED', 'MCP runtime disposed')
  }

  private ok<T>(structuredContent: T): SshMcpToolResult<T> {
    return resultOk(structuredContent)
  }

  private error(code: SshMcpToolErrorCode, message: string, cls?: SshMcpErrorPayload['class']): SshMcpToolResult<SshMcpErrorPayload> {
    return resultError(code, message, cls)
  }
}

/**
 * Install the AST engine before classifying a command. Imported lazily so that
 * unrelated tool calls never pay for the wasm, and never fatal: if it fails the
 * classifier keeps running in text mode, which fails closed on anything it
 * cannot decide.
 */
async function readyCommandClassifier(): Promise<void> {
  try {
    const { ensureBashAstReady } = await import('./bashParser')
    await ensureBashAstReady()
  } catch (err) {
    console.warn('[MCP] bash AST unavailable, classifying with text rules:', err)
  }
}

export function createSshMcpRuntime(opts: SshMcpRuntimeOptions): SshMcpRuntime {
  return new SshMcpRuntime(opts)
}
