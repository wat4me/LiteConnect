import { beforeAll, expect, it, vi } from 'vitest'
import { initBashAst } from '../../mcp/bashParser'
import type { SshMcpRuntime } from '../../mcp/runtime'
import type { AiChatStreamPayload } from '../../../shared/types/ai'
import { createAiStreamControl, resolveToolApproval } from './streamControl'
import { executeAiToolCall } from './toolExecution'
import type { AiToolExecutionContext } from './toolExecutionContext'

beforeAll(async () => { expect((await initBashAst()).ok).toBe(true) })

const chain = 'cd /tmp/demo && mkdir -p logs && ls -ld logs'

function fixture() {
  let generation = 1
  let counter = 0
  const call = vi.fn(async () => ({ isError: false, content: 'ok' }))
  const runtime = {
    call,
    getSessionSnapshot: (sessionId: string) => ({ sessionId, generation }),
  } as unknown as SshMcpRuntime
  return {
    call,
    reconnect: () => { generation++ },
    async exec(command: string, options: Partial<AiToolExecutionContext> & { decide?: 'allow' | 'remember' | 'directory' | 'deny'; args?: Record<string, unknown> } = {}) {
      const { decide = 'deny', args, ...overrides } = options
      const requestId = `remember-${++counter}`
      const ownerId = options.transferContext?.ownerId ?? 1
      const control = createAiStreamControl(requestId, ownerId)
      const events: AiChatStreamPayload[] = []
      try {
        const result = await executeAiToolCall({ id: 'call', type: 'function', function: {
          name: 'exec', arguments: JSON.stringify({ command, risk: 'write', explanation: 'Prepare logs', ...args }),
        } }, {
          requestId, sshMcpRuntime: runtime, boundSessionId: 'server-a', signal: control.controller.signal,
          transferContext: { ownerId, conversationId: 'conversation-1', threadId: 'thread-1' },
          getToolPermission: () => 'ask', send: event => events.push(event),
          onToolApprovalRequested: () => {
            expect(resolveToolApproval(requestId, 'call', decide !== 'deny', ownerId, decide === 'directory' ? decide : decide === 'remember')).toBe(true)
          },
          ...overrides,
        })
        const ask = events.find(event => event.type === 'tool' && event.value.phase === 'ask')
        return { ask: ask?.value, status: result?.run.status }
      } finally {
        control.cleanup()
      }
    },
  }
}

it('reuses explicit approval for the same write steps despite whitespace and trailing read checks', async () => {
  const run = fixture()
  expect((await run.exec(chain, { decide: 'remember' })).ask).toMatchObject({ canRememberApproval: true })
  const variant = 'cd  /tmp/demo&&mkdir -p logs  && pwd && stat logs'
  expect(await run.exec(variant)).toEqual({ ask: undefined, status: 'done' })
  expect(run.call).toHaveBeenLastCalledWith('exec', expect.objectContaining({ command: variant }), expect.objectContaining({
    approvalMode: 'deny-destructive', expectedExecSession: { sessionId: 'server-a', generation: 1 },
  }))
})

it('keeps one-shot approval one-shot and requires a match on working directory, write arguments and prior conditions', async () => {
  const run = fixture()
  await run.exec(chain, { decide: 'allow' })
  expect((await run.exec(chain)).status).toBe('denied')
  await run.exec(chain, { decide: 'remember' })
  for (const command of ['cd /tmp/other && mkdir -p logs', 'cd /tmp/demo && mkdir -p archive', 'cd /tmp/demo && ls guard && mkdir -p logs', 'cd /tmp/demo && mkdir -p logs && touch marker']) {
    expect(await run.exec(command)).toMatchObject({ ask: { canRememberApproval: true }, status: 'denied' })
  }
})

it('scopes remembered commands to the owning window and live SSH transport generation', async () => {
  const run = fixture()
  await run.exec(chain, { decide: 'remember' })
  expect((await run.exec(chain, { transferContext: { ownerId: 2, conversationId: 'conversation-2', threadId: 'thread-2' } })).status).toBe('denied')
  expect((await run.exec(chain, { boundSessionId: 'server-b' })).status).toBe('denied')
  expect((await run.exec(chain, { getToolPermission: () => 'readonly' })).status).toBe('blocked')
  run.reconnect()
  expect((await run.exec(chain)).status).toBe('denied')
  expect(run.call).toHaveBeenCalledTimes(1)
})

it('offers only one-shot approvals for complex shells or execution contexts', async () => {
  const run = fixture()
  await run.exec(chain, { decide: 'remember' })
  for (const command of [
    'cd /tmp/demo && mkdir -p "$FOLDER"',
    'cd /tmp/demo && mkdir -p logs > output',
    'cd /tmp/demo && mkdir -p logs || pwd',
    'cd /tmp/demo && mkdir -p logs; pwd',
    'cd /tmp/demo && mkdir -p logs &',
    'cd /tmp/demo && mkdir -p logs && (pwd)',
    'cd /tmp/demo && mkdir -p logs && sudo stat logs',
  ]) {
    const result = await run.exec(command)
    expect(result.ask).toBeDefined()
    expect(result.ask?.canRememberApproval).toBeUndefined()
    expect(result.status).toBe('denied')
  }
  for (const options of [{ args: { background: true } }, { args: { stdin: 'text' } }, { foregroundOnly: true }]) {
    const result = await run.exec(chain, options)
    expect(result.ask).toBeDefined()
    expect(result.ask?.canRememberApproval).toBeUndefined()
  }
  expect(run.call).toHaveBeenCalledTimes(1)
})

it('preserves quoted && as an argument and does not grant separate permissions to steps', async () => {
  const run = fixture()
  await run.exec("mkdir -p 'first && second' && touch marker", { decide: 'remember' })
  expect((await run.exec("mkdir -p 'first && second' && touch marker && ls")).status).toBe('done')
  expect((await run.exec("mkdir -p 'first && second'")).status).toBe('denied')
  expect((await run.exec('touch marker')).status).toBe('denied')
})

it('offers the reviewed directory scope and uses the guarded executor for save and reuse', async () => {
  const run = fixture()
  const rule = { id: 'rule', parent: '/tmp/demo', connectionName: 'Server', host: 'server.test', port: 22, username: 'ops' }
  let active = false
  const guarded = vi.fn(async (_target: unknown, _operation: unknown, _ruleId: string, save: boolean) => {
    active ||= save
    return { isError: false, content: 'ok' }
  })
  const sshMcpRuntime = {
    call: run.call,
    getSessionSnapshot: (sessionId: string) => ({ sessionId, generation: 1 }),
    prepareDirectoryApproval: async () => ({ rule, active }),
    runDirectoryApproval: guarded,
  } as unknown as SshMcpRuntime
  expect((await run.exec(chain, { sshMcpRuntime })).status).toBe('denied')
  expect(guarded).not.toHaveBeenCalled()
  const saving = await run.exec(chain, { sshMcpRuntime, decide: 'directory' })
  expect(saving.ask?.directoryApproval).toMatchObject(rule)
  expect(saving.status).toBe('done')
  expect((await run.exec('mkdir -p /tmp/demo/next', { sshMcpRuntime })).ask).toBeUndefined()
  expect(guarded.mock.calls.map(([, , id, save]) => [id, save])).toEqual([['rule', true], ['rule', false]])
  expect((await run.exec(chain, { sshMcpRuntime, getToolPermission: () => 'readonly' })).status).toBe('blocked')
  expect(guarded).toHaveBeenCalledTimes(2)
  expect(run.call).not.toHaveBeenCalled()
})
