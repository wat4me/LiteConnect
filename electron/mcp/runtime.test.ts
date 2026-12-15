import { afterEach, describe, expect, it, vi } from 'vitest'
import { SSH_MCP_TOOLS } from '../../shared/mcp/tools'
import { createSshMcpRuntime, type SshMcpRuntime } from './runtime'
import type { SshMcpSessionPort } from './ports'
import type { SessionSnapshot } from '../ssh/types'
import type { SessionExecResult } from '../ssh/sessionExec'
import { tmpdir } from 'os'
import { join } from 'path'
import type { DirectoryApprovalRule, DirectoryApprovalStore } from '../../shared/mcp/directoryApprovals'
import { DIRECTORY_APPROVAL_MISMATCH_EXIT, DIRECTORY_APPROVAL_READY } from './directoryApprovals'

const SESSION_ID = '550e8400-e29b-41d4-a716-446655440000'
const CONNECTION_ID = '660e8400-e29b-41d4-a716-446655440000'
const NEW_CONNECTION_ID = '770e8400-e29b-41d4-a716-446655440000'
const runtimes: SshMcpRuntime[] = []
afterEach(() => { for (const runtime of runtimes.splice(0)) runtime.dispose() })

function snapshot(over: Partial<SessionSnapshot> = {}): SessionSnapshot {
  return {
    sessionId: SESSION_ID,
    connectionId: CONNECTION_ID,
    connectionName: 'web-1',
    generation: 1,
    hasSftp: false,
    ...over,
  }
}

function fakeSsh(over: Partial<SshMcpSessionPort> = {}): SshMcpSessionPort {
  let snap: SessionSnapshot | undefined = snapshot()
  return {
    listSessionSnapshots: () => (snap ? [snap] : []),
    getSessionSnapshot: (id) => (snap && snap.sessionId === id ? snap : undefined),
    getSessionGeneration: () => snap?.generation ?? 0,
    executeSessionExec: vi.fn(async () => ({
      stdout: 'ok',
      stderr: '',
      exitCode: 0,
      truncated: false,
    } satisfies SessionExecResult)),
    initSftp: vi.fn(async () => {
      if (snap) snap = { ...snap, hasSftp: true }
    }),
    sftpReaddir: vi.fn(async () => [
      {
        name: 'a.txt',
        path: '/var/a.txt',
        isDirectory: false,
        isSymlink: false,
        size: 3,
        modifyTime: 1,
        permissions: '-rw-r--r--',
      },
    ]),
    sftpReadFile: vi.fn(async () => 'file-body'),
    sftpReadFileRange: vi.fn(async () => ({
      buffer: Buffer.from('file-body'),
      size: 9,
      eof: true,
    })),
    sftpWriteFile: vi.fn(async () => {}),
    sftpWriteBuffer: vi.fn(async () => {}),
    sftpDownload: vi.fn(async () => {}),
    sftpUpload: vi.fn(async () => {}),
    sftpStat: vi.fn(async () => ({
      mode: '644',
      size: 9,
      uid: 0,
      gid: 0,
      atime: 1,
      mtime: 2,
    })),
    connectSaved: vi.fn(async () => ({ sessionId: SESSION_ID, reused: true })),
    disconnectSession: vi.fn(),
    openShellChannel: vi.fn(async () => {
      const { PassThrough } = await import('stream')
      const ch = new PassThrough() as PassThrough & { setWindow: (rows: number, cols: number) => void }
      ch.setWindow = vi.fn()
      return ch
    }),
    beginSessionExec: vi.fn(async () => {
      let cancel = () => {}
      const promise = Promise.resolve({
        stdout: 'ok',
        stderr: '',
        exitCode: 0,
        truncated: false,
      } satisfies SessionExecResult)
      return { promise, cancel }
    }),
    ...over,
  }
}

function makeRuntime(over: Partial<SshMcpSessionPort> = {}, extras?: { approvalMode?: 'auto' | 'ask-destructive' | 'deny-destructive'; requestApproval?: (req: any) => Promise<boolean>; getDownloadSettings?: () => import('./ports').McpDownloadSettings; directoryApprovals?: DirectoryApprovalStore }) {
  const ssh = fakeSsh(over)
  const listed = [
    {
      id: CONNECTION_ID,
      name: 'web-1',
      host: '10.0.0.8',
      port: 22,
      username: 'deploy',
      group: 'grp-1',
    },
  ]
  const runtime = createSshMcpRuntime({
    ssh,
    connections: {
      listPublicConnections: () => listed,
      listGroups: () => [{ id: 'grp-1', name: 'prod' }],
      saveConnection: vi.fn(async (draft) => {
        const row = {
          id: NEW_CONNECTION_ID,
          name: draft.name,
          host: draft.host,
          port: draft.port,
          username: draft.username,
          group: draft.group,
        }
        listed.push(row)
        return { ...row, created: true }
      }),
    },
    metrics: {
      getCached: (id) => (id === SESSION_ID ? { hostname: 'web-1', cpu: { usage: 10 } } : undefined),
    },
    approvalMode: extras?.approvalMode,
    requestApproval: extras?.requestApproval,
    getDownloadSettings: extras?.getDownloadSettings,
    directoryApprovals: extras?.directoryApprovals,
  })
  runtimes.push(runtime)
  return { runtime, ssh }
}

describe('SshMcpRuntime', () => {
  it('saves a reviewed mkdir scope and reuses it only on the verified host and parent until revoked', async () => {
    const rules = new Map<string, DirectoryApprovalRule>()
    const directoryApprovals = {
      list: () => [...rules.values()], has: (id: string) => rules.has(id),
      save: (rule: DirectoryApprovalRule) => { rules.set(rule.id, rule) }, revoke: (id: string) => { rules.delete(id) },
    }
    const endpoint = { host: 'reports.example.test', port: 22, username: 'ops', fingerprint: 'SHA256:verified' }
    let session = snapshot({ verifiedEndpoint: endpoint })
    let remotePathChanged = false
    const beginSessionExec = vi.fn(async (_id: string, command: string) => {
      const probe = command.includes(DIRECTORY_APPROVAL_READY)
      return { cancel: () => {}, promise: Promise.resolve({
        stdout: probe && !remotePathChanged ? DIRECTORY_APPROVAL_READY : '', stderr: '',
        exitCode: remotePathChanged ? DIRECTORY_APPROVAL_MISMATCH_EXIT : 0, truncated: false,
      }) }
    })
    const { runtime } = makeRuntime({
      getSessionSnapshot: () => session, getSessionGeneration: () => session.generation, beginSessionExec,
    }, { directoryApprovals })
    const signal = new AbortController().signal
    const first = { parent: '/srv/reports', child: '2026-11', checks: [] }
    const second = { ...first, child: '2026-12' }
    const prepare = (operation = second) => runtime.prepareDirectoryApproval(session, operation, signal)
    const original = (await prepare(first))!
    expect(original.active).toBe(false)
    expect(original.rule).toMatchObject({ host: endpoint.host, port: endpoint.port, username: endpoint.username, parent: first.parent })
    expect(original.rule).not.toHaveProperty('fingerprint')
    expect((await runtime.runDirectoryApproval(session, first, original.rule.id, true, undefined, signal)).isError).toBe(false)
    expect(runtime.listDirectoryApprovals()).toHaveLength(1)
    expect(beginSessionExec.mock.calls[1][1]).toContain('command -p mkdir')
    session = { ...session, generation: 2 }
    expect(await prepare()).toMatchObject({ active: true, rule: { id: original.rule.id } })
    expect((await runtime.runDirectoryApproval(session, second, original.rule.id, false, undefined, signal)).isError).toBe(false)
    expect((await prepare({ ...second, parent: '/srv/other' }))?.active).toBe(false)
    session = { ...session, verifiedEndpoint: { ...endpoint, fingerprint: 'SHA256:replacement' } }
    expect((await prepare())?.active).toBe(false)
    session = { ...session, verifiedEndpoint: endpoint }
    remotePathChanged = true
    expect(await prepare()).toBeUndefined()
    remotePathChanged = false
    runtime.revokeDirectoryApproval(runtime.listDirectoryApprovals()[0].id)
    expect(runtime.listDirectoryApprovals()).toEqual([])
    expect((await prepare())?.active).toBe(false)
    const revoked = await runtime.runDirectoryApproval(session, second, original.rule.id, false, undefined, signal)
    expect(revoked.structuredContent).toMatchObject({ code: 'APPROVAL_REQUIRED' })
    expect(beginSessionExec.mock.calls.filter(([, command]) => !command.includes(DIRECTORY_APPROVAL_READY))).toHaveLength(2)
  })

  it('rejects a remembered approval after the target SSH session generation changes', async () => {
    const { runtime, ssh } = makeRuntime({ getSessionSnapshot: () => snapshot({ generation: 2 }), getSessionGeneration: () => 2 })
    const result = await runtime.call('exec', { sessionId: SESSION_ID, command: 'mkdir -p /tmp/demo' }, {
      approvalMode: 'deny-destructive', expectedExecSession: { sessionId: SESSION_ID, generation: 1 },
    })
    expect(result.structuredContent).toMatchObject({ code: 'SESSION_STALE' })
    expect(ssh.executeSessionExec).not.toHaveBeenCalled()
  })

  it('exposes current local download settings separately from remote sessions', () => {
    let directory = join(tmpdir(), 'downloads-one')
    const { runtime } = makeRuntime({}, { getDownloadSettings: () => ({ directory, conflict: 'rename' }) })
    expect(runtime.getLocalEnvironment()).toEqual({ platform: process.platform, defaultDownloadDirectory: directory })
    directory = join(tmpdir(), 'downloads-two')
    expect(runtime.getLocalEnvironment().defaultDownloadDirectory).toBe(directory)
  })

  it.skipIf(process.platform !== 'win32')('rejects remote-style local destinations before touching SFTP on Windows', async () => {
    const { runtime, ssh } = makeRuntime()
    const result = await runtime.call('download_file', { sessionId: SESSION_ID, remotePath: '/var/app.log', localPath: '/tmp/app.log' })
    expect(result.isError).toBe(true)
    expect(result.structuredContent).toMatchObject({ code: 'INVALID_PATH', message: expect.stringContaining('omit localPath') })
    expect(ssh.sftpStat).not.toHaveBeenCalled()
    expect(ssh.sftpDownload).not.toHaveBeenCalled()
  })
  it('allows omitting the local path and returns the actual renamed download destination', async () => {
    const localPath = join(tmpdir(), 'downloaded (1).log')
    const { runtime, ssh } = makeRuntime({ sftpDownload: vi.fn(async () => ({ localPath })) })
    const result = await runtime.call('download_file', { sessionId: SESSION_ID, remotePath: '/app.log' })
    expect(result.isError).toBe(false)
    expect(result.structuredContent).toMatchObject({ localPath, bytes: 9 })
    expect(ssh.sftpDownload).toHaveBeenCalledWith(SESSION_ID, '/app.log', undefined, undefined)
  })
  it('passes trusted conversation metadata and request cancellation through a file download', async () => {
    const { runtime, ssh } = makeRuntime()
    const options = { signal: new AbortController().signal, transferContext: { ownerId: 3, conversationId: 'workspace:download', threadId: 'thread-download' } }
    const local = join(tmpdir(), 'liteai-runtime-transfer-test.log')
    const result = await runtime.call('download_file', { sessionId: SESSION_ID, remotePath: '/var/app.log', localPath: local }, options)
    expect(result.isError).toBe(false)
    expect(ssh.sftpDownload).toHaveBeenCalledWith(SESSION_ID, '/var/app.log', local, options)
  })
  it('disposes jobs and subscriptions once without closing user SSH or waking observers', async () => {
    let settle!: (value: SessionExecResult) => void
    const promise = new Promise<SessionExecResult>(resolve => { settle = resolve })
    const cancel = vi.fn()
    const unsubscribe = vi.fn()
    const { runtime, ssh } = makeRuntime({
      beginSessionExec: vi.fn(async () => ({ promise, cancel })),
      onSessionTeardown: () => unsubscribe,
    })
    const reply = await runtime.call('exec', { sessionId: SESSION_ID, command: 'uptime', background: true })
    expect(reply.isError).toBe(false)
    const changed = vi.fn()
    const settled = vi.fn()
    runtime.onJobsChanged(changed)
    runtime.onJobSettled(settled)
    runtime.dispose()
    runtime.dispose()
    expect(cancel).toHaveBeenCalledOnce()
    expect(unsubscribe).toHaveBeenCalledOnce()
    expect(runtime.listJobs()).toEqual([])
    expect(runtime.hasSession(SESSION_ID)).toBe(false)
    expect(ssh.disconnectSession).not.toHaveBeenCalled()
    settle({ stdout: 'late', stderr: '', exitCode: 0, truncated: false })
    await Promise.resolve()
    expect(changed).not.toHaveBeenCalled()
    expect(settled).not.toHaveBeenCalled()
    expect(runtime.listJobs()).toEqual([])
    expect((await runtime.call('exec', { sessionId: SESSION_ID, command: 'uptime' })).isError).toBe(true)
    expect(ssh.executeSessionExec).not.toHaveBeenCalled()
  })

  it('rejects startAfterMs on the external exec path instead of running the command now', async () => {
    const { runtime } = makeRuntime()
    const reply = await runtime.call('exec', { sessionId: SESSION_ID, command: 'uptime', background: true, startAfterMs: 60_000 })
    expect(reply.isError).toBe(true)
    expect((reply.structuredContent as { code: string }).code).toBe('INVALID_ARGUMENTS')
    expect(runtime.listJobs()).toEqual([])
  })

  it('cancels a background handle that arrives after disposal', async () => {
    let open!: (value: { promise: Promise<SessionExecResult>; cancel: () => void }) => void
    const beginSessionExec = vi.fn(() => new Promise<{ promise: Promise<SessionExecResult>; cancel: () => void }>(resolve => { open = resolve }))
    const { runtime } = makeRuntime({ beginSessionExec })
    const reply = runtime.call('exec', { sessionId: SESSION_ID, command: 'uptime', background: true })
    await vi.waitFor(() => expect(beginSessionExec).toHaveBeenCalledOnce())
    runtime.dispose()
    const cancel = vi.fn()
    open({ promise: Promise.reject(new Error('cancelled late channel')), cancel })
    expect((await reply).isError).toBe(true)
    expect(cancel).toHaveBeenCalledOnce()
    expect(runtime.listJobs()).toEqual([])
  })

  it('does not execute an approval granted after disposal', async () => {
    let approve!: (value: boolean) => void
    const requestApproval = vi.fn(() => new Promise<boolean>(resolve => { approve = resolve }))
    const { runtime, ssh } = makeRuntime({}, { approvalMode: 'ask-destructive', requestApproval })
    const reply = runtime.call('exec', { sessionId: SESSION_ID, command: 'rm -rf /tmp/example' })
    await vi.waitFor(() => expect(requestApproval).toHaveBeenCalledOnce())
    runtime.dispose()
    approve(true)
    expect((await reply).isError).toBe(true)
    expect(ssh.executeSessionExec).not.toHaveBeenCalled()
    expect(ssh.beginSessionExec).not.toHaveBeenCalled()
  })

  it('lists the P0 tool catalog', () => {
    const { runtime } = makeRuntime()
    expect(runtime.listTools().map((t) => t.name)).toEqual(SSH_MCP_TOOLS.map((t) => t.name))
  })

  it('lists connections and marks open sessions', async () => {
    const { runtime } = makeRuntime()
    const result = await runtime.call('list_connections', {})
    expect(result.isError).toBe(false)
    const payload = result.structuredContent as { connections: Array<{ id: string; hasOpenSession: boolean; host: string }> }
    expect(payload.connections[0]).toMatchObject({
      id: CONNECTION_ID,
      host: '10.0.0.8',
      hasOpenSession: true,
    })
  })

  it('joins session snapshots with public connection fields', async () => {
    const { runtime } = makeRuntime()
    const result = await runtime.call('list_sessions', {})
    expect(result.isError).toBe(false)
    const payload = result.structuredContent as { sessions: Array<{ sessionId: string; host: string; username: string; healthy: boolean }> }
    expect(payload.sessions[0]).toMatchObject({
      sessionId: SESSION_ID,
      host: '10.0.0.8',
      username: 'deploy',
      healthy: true,
    })
  })

  it('rejects unknown tools and missing sessions', async () => {
    const { runtime } = makeRuntime()
    const unknown = await runtime.call('rm_rf', {})
    expect(unknown.isError).toBe(true)
    expect((unknown.structuredContent as { code: string }).code).toBe('UNKNOWN_TOOL')

    const missing = await runtime.call('exec', {
      sessionId: '770e8400-e29b-41d4-a716-446655440000',
      command: 'ls',
    })
    expect(missing.isError).toBe(true)
    expect((missing.structuredContent as { code: string }).code).toBe('SESSION_NOT_FOUND')
  })

  it('runs a read-only exec and returns exit code', async () => {
    const { runtime, ssh } = makeRuntime({
      executeSessionExec: vi.fn(async () => ({
        stdout: 'Linux',
        stderr: '',
        exitCode: 0,
        truncated: false,
      })),
    })
    const result = await runtime.call('exec', { sessionId: SESSION_ID, command: 'uname -a' })
    expect(result.isError).toBe(false)
    expect(result.structuredContent).toMatchObject({
      exitCode: 0,
      stdout: 'Linux',
      class: 'read-only',
    })
    expect(ssh.executeSessionExec).toHaveBeenCalled()
  })

  it('stops an in-flight foreground exec when the AI request is aborted', async () => {
    const cancel = vi.fn()
    const beginSessionExec = vi.fn(async () => ({
      promise: new Promise<SessionExecResult>(() => {}),
      cancel,
    }))
    const { runtime, ssh } = makeRuntime({ beginSessionExec })
    const controller = new AbortController()
    const resultPromise = runtime.call('exec', {
      sessionId: SESSION_ID,
      command: 'sleep 100',
    }, { approvalMode: 'auto', signal: controller.signal })

    await vi.waitFor(() => expect(beginSessionExec).toHaveBeenCalledOnce())
    controller.abort()
    let timeout: ReturnType<typeof setTimeout> | undefined
    const timeoutPromise = new Promise<never>((_, reject) => {
      timeout = setTimeout(() => reject(new Error('Abort did not settle the tool')), 2000)
    })
    const result = await Promise.race([resultPromise, timeoutPromise]).finally(() => clearTimeout(timeout))
    expect(result.isError).toBe(true)
    expect(cancel).toHaveBeenCalledOnce()
    expect(ssh.executeSessionExec).not.toHaveBeenCalled()
  })

  it('does not treat a non-zero exit as a tool error', async () => {
    const { runtime } = makeRuntime({
      executeSessionExec: vi.fn(async () => ({
        stdout: '',
        stderr: 'not found',
        exitCode: 2,
        truncated: false,
      })),
    })
    const result = await runtime.call('exec', { sessionId: SESSION_ID, command: 'ls /nope' })
    expect(result.isError).toBe(false)
    expect((result.structuredContent as { exitCode: number }).exitCode).toBe(2)
  })

  it('denies destructive and forbidden exec by default', async () => {
    const { runtime, ssh } = makeRuntime()
    const dest = await runtime.call('exec', { sessionId: SESSION_ID, command: 'rm -rf /tmp/x' })
    expect(dest.isError).toBe(true)
    expect((dest.structuredContent as { code: string }).code).toBe('DESTRUCTIVE_DENIED')

    const forbidden = await runtime.call('exec', { sessionId: SESSION_ID, command: 'rm -rf /' })
    expect(forbidden.isError).toBe(true)
    expect((forbidden.structuredContent as { code: string }).code).toBe('DESTRUCTIVE_DENIED')
    expect(ssh.executeSessionExec).not.toHaveBeenCalled()
  })

  it('asks the MCP client to confirm instead of denying when no in-app approver is bound', async () => {
    const { runtime, ssh } = makeRuntime({}, { approvalMode: 'ask-destructive' })
    const dest = await runtime.call('exec', { sessionId: SESSION_ID, command: 'rm -rf /tmp/x' })
    expect(dest.isError).toBe(true)
    expect((dest.structuredContent as { code: string }).code).toBe('APPROVAL_REQUIRED')
    expect(dest.content).toContain('confirmed=true')
    expect(ssh.executeSessionExec).not.toHaveBeenCalled()
  })

  it('retries a destructive command after the MCP client sets confirmed=true', async () => {
    const { runtime, ssh } = makeRuntime(
      {
        executeSessionExec: vi.fn(async () => ({
          stdout: '',
          stderr: '',
          exitCode: 0,
          truncated: false,
        })),
      },
      { approvalMode: 'ask-destructive' },
    )
    const dest = await runtime.call('exec', {
      sessionId: SESSION_ID,
      command: 'rm -rf /tmp/x',
      confirmed: true,
    })
    expect(dest.isError).toBe(false)
    expect(ssh.executeSessionExec).toHaveBeenCalled()

    const forbidden = await runtime.call('exec', {
      sessionId: SESSION_ID,
      command: 'rm -rf /',
      confirmed: true,
    })
    expect(forbidden.isError).toBe(true)
    expect((forbidden.structuredContent as { code: string }).code).toBe('DESTRUCTIVE_DENIED')
  })

  it('allows a per-call auto override after the UI already confirmed', async () => {
    const { runtime, ssh } = makeRuntime({
      executeSessionExec: vi.fn(async () => ({
        stdout: '',
        stderr: '',
        exitCode: 0,
        truncated: false,
      })),
    })
    const dest = await runtime.call('exec', { sessionId: SESSION_ID, command: 'rm -rf /tmp/x' }, { approvalMode: 'auto' })
    expect(dest.isError).toBe(false)
    expect(ssh.executeSessionExec).toHaveBeenCalled()
    const forbidden = await runtime.call('exec', { sessionId: SESSION_ID, command: 'rm -rf /' }, { approvalMode: 'auto' })
    expect(forbidden.isError).toBe(false)
    expect(ssh.executeSessionExec).toHaveBeenCalledTimes(2)
  })

  it('runs a destructive command after approval', async () => {
    const { runtime, ssh } = makeRuntime(
      {
        executeSessionExec: vi.fn(async () => ({
          stdout: '',
          stderr: '',
          exitCode: 0,
          truncated: false,
        })),
      },
      { approvalMode: 'ask-destructive', requestApproval: async () => true },
    )
    const dest = await runtime.call('exec', { sessionId: SESSION_ID, command: 'rm -rf /tmp/x' })
    expect(dest.isError).toBe(false)
    expect(ssh.executeSessionExec).toHaveBeenCalled()
  })

  it('maps generation changes to SESSION_STALE', async () => {
    const { runtime } = makeRuntime({
      executeSessionExec: vi.fn(async () => {
        throw new Error('SSH session generation changed')
      }),
    })
    const result = await runtime.call('exec', { sessionId: SESSION_ID, command: 'ls' })
    expect(result.isError).toBe(true)
    expect((result.structuredContent as { code: string }).code).toBe('SESSION_STALE')
  })

  it('reads / lists / stats over SFTP after init', async () => {
    const { runtime, ssh } = makeRuntime()
    const file = await runtime.call('read_file', { sessionId: SESSION_ID, path: '/etc/os-release' })
    expect(file.isError).toBe(false)
    expect(file.structuredContent).toMatchObject({
      path: '/etc/os-release',
      content: '1\tfile-body',
      lineNumbers: true,
      eof: true,
      size: 9,
      startLine: 1,
      lineCount: 1,
    })

    const dir = await runtime.call('list_dir', { sessionId: SESSION_ID, path: '/var' })
    expect(dir.isError).toBe(false)
    expect((dir.structuredContent as { total: number }).total).toBe(1)

    const stat = await runtime.call('stat_path', { sessionId: SESSION_ID, path: '/etc/os-release' })
    expect(stat.isError).toBe(false)
    expect((stat.structuredContent as { mode: string }).mode).toBe('644')
    expect(ssh.initSftp).toHaveBeenCalled()
  })

  it('rejects parent-directory paths', async () => {
    const { runtime } = makeRuntime()
    const result = await runtime.call('read_file', { sessionId: SESSION_ID, path: '/var/../etc/shadow' })
    expect(result.isError).toBe(true)
    expect((result.structuredContent as { code: string }).code).toBe('INVALID_PATH')
  })

  it('returns cached metrics or MONITOR_NOT_STARTED', async () => {
    const { runtime } = makeRuntime()
    const hit = await runtime.call('get_metrics', { sessionId: SESSION_ID })
    expect(hit.isError).toBe(false)
    expect(hit.structuredContent).toMatchObject({
      sessionId: SESSION_ID,
      metrics: { hostname: 'web-1' },
    })

    const empty = createSshMcpRuntime({
      ssh: fakeSsh(),
      connections: {
        listPublicConnections: () => [],
        listGroups: () => [],
        saveConnection: async () => {
          throw new Error('unused')
        },
      },
    })
    const miss = await empty.call('get_metrics', { sessionId: SESSION_ID })
    expect(miss.isError).toBe(true)
    expect((miss.structuredContent as { code: string }).code).toBe('MONITOR_NOT_STARTED')
  })

  it('connects a saved host by id or exact name', async () => {
    const { runtime, ssh } = makeRuntime()
    const byId = await runtime.call('connect', { connectionId: CONNECTION_ID })
    expect(byId.isError).toBe(false)
    expect(byId.structuredContent).toMatchObject({
      sessionId: SESSION_ID,
      connectionId: CONNECTION_ID,
      reused: true,
      host: '10.0.0.8',
    })

    const byName = await runtime.call('connect', { name: 'web-1' })
    expect(byName.isError).toBe(false)
    expect(ssh.connectSaved).toHaveBeenCalled()
  })

  it('saves a new host and can open it', async () => {
    const { runtime, ssh } = makeRuntime()
    const saved = await runtime.call('save_connection', {
      host: '10.1.2.3',
      username: 'root',
      password: 'pw',
    })
    expect(saved.isError).toBe(false)
    expect(saved.structuredContent).toMatchObject({
      host: '10.1.2.3',
      username: 'root',
      created: true,
    })
    expect(JSON.stringify(saved.structuredContent)).not.toContain('pw')

    const opened = await runtime.call('save_connection', {
      host: '10.1.2.3',
      username: 'root',
      password: 'pw',
      connect: true,
    })
    expect(opened.isError).toBe(false)
    expect(opened.structuredContent).toMatchObject({ sessionId: SESSION_ID })
    expect(ssh.connectSaved).toHaveBeenCalled()
  })

  it('rejects save_connection without auth', async () => {
    const { runtime } = makeRuntime()
    const result = await runtime.call('save_connection', { host: '10.1.2.3', username: 'root' })
    expect(result.isError).toBe(true)
    expect((result.structuredContent as { code: string }).code).toBe('INVALID_ARGUMENTS')
  })

  it('rejects unknown or missing connect targets', async () => {
    const { runtime } = makeRuntime()
    const missing = await runtime.call('connect', { name: 'no-such-host' })
    expect(missing.isError).toBe(true)
    expect((missing.structuredContent as { code: string }).code).toBe('CONNECTION_NOT_FOUND')

    const empty = await runtime.call('connect', {})
    expect(empty.isError).toBe(true)
    expect((empty.structuredContent as { code: string }).code).toBe('CONNECTION_NOT_FOUND')
  })

  it('disconnects a session and reports missing ids', async () => {
    const { runtime, ssh } = makeRuntime()
    const closed = await runtime.call('disconnect', { sessionId: SESSION_ID })
    expect(closed.isError).toBe(false)
    expect(closed.structuredContent).toMatchObject({ closed: [SESSION_ID], count: 1 })
    expect(ssh.disconnectSession).toHaveBeenCalledWith(SESSION_ID)

    const missing = await runtime.call('disconnect', {
      sessionId: '770e8400-e29b-41d4-a716-446655440000',
    })
    expect(missing.isError).toBe(false)
    expect((missing.structuredContent as { missing: string[] }).missing).toHaveLength(1)
  })

  it('writes a remote file over SFTP', async () => {
    const { runtime, ssh } = makeRuntime()
    const result = await runtime.call('write_file', {
      sessionId: SESSION_ID,
      path: '/tmp/app.conf',
      content: 'listen 80',
    })
    expect(result.isError).toBe(false)
    expect(ssh.sftpWriteBuffer).toHaveBeenCalled()
    expect(result.structuredContent).toMatchObject({ path: '/tmp/app.conf', bytes: 9 })
  })

  it('pages a large file with offset/length instead of rejecting it', async () => {
    const { runtime, ssh } = makeRuntime({
      sftpReadFileRange: vi.fn(async (_id, _path, offset, length) => ({
        buffer: Buffer.from('ABCD'.slice(offset, offset + length)),
        size: 4,
        eof: offset + length >= 4,
      })),
    })
    const first = await runtime.call('read_file', { sessionId: SESSION_ID, path: '/var/log/app.log', offset: 0, length: 2 })
    expect(first.isError).toBe(false)
    expect(first.structuredContent).toMatchObject({ content: 'AB', eof: false, nextOffset: 2, size: 4 })
    const rest = await runtime.call('read_file', { sessionId: SESSION_ID, path: '/var/log/app.log', offset: 2, length: 2 })
    expect(rest.structuredContent).toMatchObject({ content: 'CD', eof: true })
    expect(ssh.sftpReadFileRange).toHaveBeenCalled()
  })

  it('rejects a changed file after approval even if the old fragment still matches', async () => {
    const { runtime, ssh } = makeRuntime()
    const input = { sessionId: SESSION_ID, path: '/x' }
    const fileApproval = await runtime.captureFileApproval(input)
    vi.mocked(ssh.sftpReadFileRange).mockResolvedValueOnce({ buffer: Buffer.from('file-else'), size: 9, eof: true })
    const changed = await runtime.call('edit_file', { ...input, oldString: 'file', newString: 'new' }, { fileApproval })
    expect(changed.isError).toBe(true)
    expect(ssh.sftpWriteBuffer).not.toHaveBeenCalled()
    const swapped = await runtime.call('write_file', { ...input, path: '/y', content: 'new' }, { fileApproval })
    expect(swapped.isError).toBe(true)
    expect(ssh.sftpWriteBuffer).not.toHaveBeenCalled()
    await runtime.call('write_file', { ...input, content: 'new' }, { fileApproval })
    expect(ssh.sftpWriteBuffer).toHaveBeenCalledWith(SESSION_ID, '/x', Buffer.from('new'), Buffer.from('file-body'))
  })

  it('keeps CRLF and the final newline in complete approval reads', async () => {
    const body = Buffer.from('a\r\nb\r\n')
    const { runtime } = makeRuntime({
      sftpReadFileRange: async () => ({ buffer: body, size: body.length, eof: true }),
    })
    const result = await runtime.call('read_file', { sessionId: SESSION_ID, path: '/x', lineNumbers: false })
    expect(result.structuredContent).toMatchObject({ content: body.toString(), truncated: false })
  })

  it('decodes characters split across SFTP chunks without replacement characters', async () => {
    const body = Buffer.from('a\n'.repeat(4095) + 'x中\n')
    const { runtime } = makeRuntime({
      sftpReadFileRange: async (_, __, offset, length) => ({
        buffer: body.subarray(offset, offset + length), size: body.length, eof: offset + length >= body.length,
      }),
    })
    const result = await runtime.call('read_file', { sessionId: SESSION_ID, path: '/x', startLine: 4096, lineNumbers: false })
    expect(result.structuredContent).toMatchObject({ content: 'x中' })
  })

  it.each([Buffer.from([0xd6, 0xd0]), Buffer.from([0])])('rejects invalid text beyond the first chunk', async tail => {
    const body = Buffer.concat([Buffer.alloc(8192, 97), tail])
    const { runtime, ssh } = makeRuntime({
      sftpReadFileRange: async (_, __, offset, length) => ({
        buffer: body.subarray(offset, offset + length), size: body.length, eof: offset + length >= body.length,
      }),
    })
    const result = await runtime.call('edit_file', { sessionId: SESSION_ID, path: '/x', oldString: 'a', newString: 'b', replaceAll: true })
    expect(result.structuredContent).toMatchObject({ code: 'NOT_A_TEXT_FILE' })
    expect(ssh.sftpWriteBuffer).not.toHaveBeenCalled()
  })

  it('replaces a unique match with edit_file and writes the whole file back', async () => {
    const written: Buffer[] = []
    const { runtime } = makeRuntime({
      sftpReadFileRange: vi.fn(async (_id: string, _path: string, offset: number, length: number) => ({
        buffer: Buffer.from('listen 80;\nserver_name a.b;\n').subarray(offset, offset + length),
        size: 28,
        eof: true,
      })),
      sftpWriteBuffer: vi.fn(async (_id: string, _path: string, buffer: Buffer) => {
        written.push(buffer)
      }),
    })
    const result = await runtime.call('edit_file', {
      sessionId: SESSION_ID,
      path: '/etc/nginx.conf',
      oldString: 'listen 80;',
      newString: 'listen 8080;',
    })
    expect(result.isError).toBe(false)
    expect(result.structuredContent).toMatchObject({ path: '/etc/nginx.conf', replaced: 1 })
    expect(written[0]?.toString('utf8')).toBe('listen 8080;\nserver_name a.b;\n')
  })

  it('refuses an ambiguous match unless replaceAll is set', async () => {
    const written: Buffer[] = []
    const body = 'listen 80;\nlisten 80;\n'
    const { runtime } = makeRuntime({
      sftpReadFileRange: vi.fn(async (_id: string, _path: string, offset: number, length: number) => ({
        buffer: Buffer.from(body).subarray(offset, offset + length),
        size: body.length,
        eof: true,
      })),
      sftpWriteBuffer: vi.fn(async (_id: string, _path: string, buffer: Buffer) => {
        written.push(buffer)
      }),
    })
    const ambiguous = await runtime.call('edit_file', {
      sessionId: SESSION_ID,
      path: '/etc/nginx.conf',
      oldString: 'listen 80;',
      newString: 'listen 8080;',
    })
    expect(ambiguous.isError).toBe(true)
    expect((ambiguous.structuredContent as { code: string }).code).toBe('NOT_UNIQUE')
    expect(ambiguous.content).toContain('replaceAll=true')
    expect(written).toHaveLength(0)

    const all = await runtime.call('edit_file', {
      sessionId: SESSION_ID,
      path: '/etc/nginx.conf',
      oldString: 'listen 80;',
      newString: 'listen 8080;',
      replaceAll: true,
    })
    expect(all.isError).toBe(false)
    expect(all.structuredContent).toMatchObject({ replaced: 2 })
    expect(written[0]?.toString('utf8')).toBe('listen 8080;\nlisten 8080;\n')
  })

  it('reports a missing match instead of writing', async () => {
    const written: Buffer[] = []
    const { runtime } = makeRuntime({
      sftpWriteBuffer: vi.fn(async (_id: string, _path: string, buffer: Buffer) => {
        written.push(buffer)
      }),
    })
    const result = await runtime.call('edit_file', {
      sessionId: SESSION_ID,
      path: '/etc/nginx.conf',
      oldString: 'nothing like this',
      newString: 'x',
    })
    expect(result.isError).toBe(true)
    expect((result.structuredContent as { code: string }).code).toBe('NOT_FOUND')
    expect(result.content).toContain('read_file')
    expect(written).toHaveLength(0)
  })

  it('refuses to edit binary files and oversized files', async () => {
    const binary = makeRuntime({
      sftpReadFileRange: vi.fn(async () => ({ buffer: Buffer.from('a\u0000b'), size: 3, eof: true })),
    })
    const binaryResult = await binary.runtime.call('edit_file', {
      sessionId: SESSION_ID,
      path: '/var/lib/x.db',
      oldString: 'a',
      newString: 'b',
    })
    expect((binaryResult.structuredContent as { code: string }).code).toBe('NOT_A_TEXT_FILE')

    const huge = makeRuntime({
      sftpReadFileRange: vi.fn(async () => ({ buffer: Buffer.alloc(0), size: 99_999_999, eof: true })),
    })
    const hugeResult = await huge.runtime.call('edit_file', {
      sessionId: SESSION_ID,
      path: '/var/log/huge.log',
      oldString: 'a',
      newString: 'b',
    })
    expect((hugeResult.structuredContent as { code: string }).code).toBe('FILE_TOO_LARGE')
  })

  it('searches with grep and does not dump the whole file', async () => {
    const { runtime, ssh } = makeRuntime({
      executeSessionExec: vi.fn(async (_id: string, command: string) => {
        if (String(command).startsWith('rg ')) {
          return {
            stdout: '/var/log/app.log:4:disk is full\n/var/log/app.log:9:disk again\n',
            stderr: '',
            exitCode: 0,
            truncated: false,
          }
        }
        return { stdout: '', stderr: 'grep: not found', exitCode: 127, truncated: false }
      }),
    })
    const result = await runtime.call('grep', {
      sessionId: SESSION_ID,
      path: '/var/log',
      pattern: 'disk',
      include: '*.log',
    })
    expect(result.isError).toBe(false)
    expect(result.structuredContent).toMatchObject({
      engine: 'rg',
      count: 2,
      truncated: false,
    })
    expect((result.structuredContent as { matches: Array<{ line: number }> }).matches[0].line).toBe(4)
    expect(ssh.executeSessionExec).toHaveBeenCalled()
  })

  it('starts a background job and returns it from get_job', async () => {
    let resolveExec: (value: SessionExecResult) => void = () => {}
    const { runtime } = makeRuntime({
      beginSessionExec: vi.fn(async () => ({
        promise: new Promise<SessionExecResult>((resolve) => {
          resolveExec = resolve
        }),
        cancel: vi.fn(),
      })),
    })
    const started = await runtime.call('exec', {
      sessionId: SESSION_ID,
      command: 'uname -a',
      background: true,
    })
    expect(started.isError).toBe(false)
    const jobId = (started.structuredContent as { jobId: string }).jobId
    expect(jobId).toBeTruthy()

    const listed = await runtime.call('list_jobs', {})
    expect((listed.structuredContent as { jobs: Array<{ status: string }> }).jobs[0].status).toBe('running')

    resolveExec({ stdout: 'Linux', stderr: '', exitCode: 0, truncated: false })
    let got = await runtime.call('get_job', { jobId })
    for (let i = 0; i < 20 && (got.structuredContent as { status: string }).status === 'running'; i++) {
      await new Promise((r) => setImmediate(r))
      got = await runtime.call('get_job', { jobId })
    }
    expect(got.structuredContent).toMatchObject({ status: 'completed', stdout: 'Linux' })
  })

  it('fans out exec across a group of open sessions', async () => {
    const { runtime, ssh } = makeRuntime()
    const result = await runtime.call('exec', { group: 'prod', command: 'uname' })
    expect(result.isError).toBe(false)
    expect(ssh.executeSessionExec).toHaveBeenCalled()
    expect(result.structuredContent).toMatchObject({ stdout: 'ok', class: 'read-only' })
  })

  it('tails a remote file from the end', async () => {
    const { runtime } = makeRuntime({
      sftpStat: vi.fn(async () => ({ mode: '644', size: 11, uid: 0, gid: 0, atime: 1, mtime: 2 })),
      sftpReadFileRange: vi.fn(async () => ({
        buffer: Buffer.from('a\nb\nc\n'),
        size: 11,
        eof: true,
      })),
    })
    const result = await runtime.call('tail_file', { sessionId: SESSION_ID, path: '/var/log/app.log', lines: 2 })
    expect(result.isError).toBe(false)
    expect(result.structuredContent).toMatchObject({ lines: ['b', 'c'], lineCount: 2 })
  })

  it('allows service status and denies restart by default', async () => {
    const { runtime, ssh } = makeRuntime()
    const status = await runtime.call('service_control', {
      sessionId: SESSION_ID,
      unit: 'nginx.service',
      action: 'status',
    })
    expect(status.isError).toBe(false)
    expect(ssh.executeSessionExec).toHaveBeenCalled()

    const restart = await runtime.call('service_control', {
      sessionId: SESSION_ID,
      unit: 'nginx.service',
      action: 'restart',
    })
    expect(restart.isError).toBe(true)
    expect((restart.structuredContent as { code: string }).code).toBe('DESTRUCTIVE_DENIED')
  })

  it('opens an agent PTY, reads the screen, and closes it', async () => {
    let channel: { write: (d: string) => boolean; setWindow?: unknown } | null = null
    const { runtime } = makeRuntime({
      openShellChannel: vi.fn(async () => {
        const { PassThrough } = await import('stream')
        const ch = new PassThrough() as PassThrough & { setWindow: () => void }
        ch.setWindow = vi.fn()
        channel = ch
        return ch
      }),
    })
    const opened = await runtime.call('pty_open', { sessionId: SESSION_ID, cols: 80, rows: 24 })
    expect(opened.isError).toBe(false)
    const ptyId = (opened.structuredContent as { ptyId: string }).ptyId
    channel!.write('Install now? [Y/n]\r\n')
    await new Promise((r) => setTimeout(r, 40))
    const screen = await runtime.call('pty_read', { ptyId, mode: 'screen' })
    expect(screen.isError).toBe(false)
    expect((screen.structuredContent as { output: string }).output).toMatch(/Install now/i)
    const closed = await runtime.call('pty_close', { ptyId })
    expect(closed.isError).toBe(false)
  })
})
