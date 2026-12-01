import { afterEach, expect, it, vi } from 'vitest'
import { useAiChat } from './useAiChat'
import type { AiChatResult, AiChatStreamPayload, AiHistoryRecord } from '../../env.d'
import { fromHistoryRecord } from '@/utils/ai/chatHistoryProjection'
import { getAiPendingAction } from '@/utils/ai/pendingAction'

vi.mock('../../i18n', () => ({ t: (key: string) => key }))
vi.mock('element-plus/es/components/message/index', () => ({ ElMessage: { warning: vi.fn() } }))
afterEach(() => vi.unstubAllGlobals())

it('continues an interrupted reply without deleting the draft or tool records', async () => {
  const sessionId = 'continue-interrupted'
  const append = vi.fn(async () => {})
  const replace = vi.fn()
  const stream = vi.fn(async (_requestId: string, messages: Array<{ role: string; content: string }>) => {
    expect(messages.map(message => message.content).join('\n')).toContain('Unfinished report')
    expect(messages.map(message => message.content).join('\n')).toContain('tool-returned-result')
    expect(messages.map(message => message.content).join('\n')).not.toContain('Private reasoning')
    return { content: 'Resumed output' }
  })
  vi.stubGlobal('window', { LiteConnect: {
    appendAiSessionHistory: append, aiSaveConversation: replace, aiChatStream: stream, onAiChatStream: () => () => {},
  } })
  const chat = useAiChat()
  const state = chat.getSessionState(sessionId)
  state.activeThreadId = 'thread'
  state.messages.push(
    { id: 'user', role: 'user', content: 'Update the service', createdAt: 1 },
    { id: 'interrupted', role: 'assistant', content: 'Unfinished report', reasoningContent: 'Private reasoning', createdAt: 2,
      error: true, status: 'error', toolRuns: [{ id: 'call', name: 'exec', args: '{}', content: 'changed', isError: false, status: 'done' }] },
  )
  expect(await chat.retryMessage(sessionId, 'interrupted', () => {})).toBe(true)
  expect(stream).toHaveBeenCalledOnce()
  expect(append).toHaveBeenCalledWith(sessionId, expect.objectContaining({ role: 'user', continuesReplyId: 'interrupted' }), 'thread')
  expect(replace).not.toHaveBeenCalled()
  expect(state.messages[1]).toMatchObject({ id: 'interrupted', error: true, toolRuns: [{ id: 'call', status: 'done' }] })
  expect(state.messages.at(-1)?.content).toBe('Resumed output')
})

it('separates the legacy fetch error from progress text after a tool run', () => {
  const record: AiHistoryRecord = {
    id: 'legacy', role: 'assistant', createdAt: 1, error: true,
    content: 'Checking.\n\nfetch failed',
    segments: [{ kind: 'content', text: 'Checking.' }, { kind: 'tool', runId: 'exec' }, { kind: 'content', text: '\n\nfetch failed' }],
  }
  expect(fromHistoryRecord(record)).toMatchObject({
    content: 'Checking.', failure: { kind: 'request', detail: 'fetch failed' },
    segments: [{ kind: 'content', text: 'Checking.' }, { kind: 'tool', runId: 'exec' }],
  })
  expect(record.segments).toHaveLength(3)
})

it('adds passive cancellation records without changing an active request or its approvals', () => {
  let receive: (event: import('@shared/types/ai').AiBackgroundReplyEvent) => void = () => {}
  const load = vi.fn()
  vi.stubGlobal('window', { LiteConnect: {
    onAiBackgroundReply: (callback: typeof receive) => { receive = callback; return () => {} },
    getAiSessionStore: load,
  } })
  const chat = useAiChat()
  const state = chat.getSessionState('passive-job-projection')
  state.activeThreadId = 'thread'
  state.loading = true
  state.activeRequestId = 'interactive-request'
  const event: import('@shared/types/ai').AiBackgroundReplyEvent = {
    sessionId: 'passive-job-projection', threadId: 'thread', requestId: 'job-result', passive: true,
    record: { id: 'job-result', role: 'assistant', content: '', status: 'completed', createdAt: 1,
      backgroundNotice: 'Application background-task completion.\n[{"jobId":"one","status":"cancelled"}]' },
  }
  receive(event)
  receive(event)
  expect(state.messages).toHaveLength(1)
  expect(state.messages[0].backgroundNotice).toContain('cancelled')
  expect(state.loading).toBe(true)
  expect(state.activeRequestId).toBe('interactive-request')
  expect(load).not.toHaveBeenCalled()
  receive({ ...event, threadId: 'other', record: { ...event.record, id: 'another' } })
  expect(state.messages).toHaveLength(1)
})

it('projects background replies, exposes approvals and stops the correct autonomous request', async () => {
  let receive: (event: import('@shared/types/ai').AiBackgroundReplyEvent) => void = () => {}
  const approve = vi.fn(async () => true)
  const abort = vi.fn(async () => true)
  vi.stubGlobal('window', { LiteConnect: {
    onAiBackgroundReply: (callback: typeof receive) => { receive = callback; return () => {} },
    getAiSessionStore: async () => ({ threads: [] }),
    aiResolveToolApproval: approve, aiAbortChatStream: abort,
  } })
  const chat = useAiChat()
  const state = chat.getSessionState('background-projection')
  state.activeThreadId = 'original-thread'
  state.loaded = true
  const event: import('@shared/types/ai').AiBackgroundReplyEvent = {
    sessionId: 'background-projection', threadId: 'original-thread', requestId: 'automatic-request',
    record: { id: 'automatic-reply', role: 'assistant', status: 'running', content: '', createdAt: 1,
      backgroundNotice: 'Application completion\n[]',
      toolRuns: [{ id: 'approval-call', name: 'exec', args: '{}', content: '', isError: false, status: 'ask' }] },
  }
  receive(event)
  expect(state.loading).toBe(true)
  expect(state.messages[0].activity?.phase).toBe('approval')
  await chat.resolveToolApproval(event.sessionId, 'approval-call', true)
  expect(approve).toHaveBeenCalledWith('automatic-request', 'approval-call', true)
  await chat.stopGeneration(event.sessionId)
  expect(abort).toHaveBeenCalledWith('automatic-request')
  receive({ ...event, record: { ...event.record, content: 'task completed', status: 'completed', toolRuns: [] } })
  expect(state.loading).toBe(false)
  expect(state.activeRequestId).toBe(null)
  expect(state.messages).toHaveLength(1)
  expect(state.messages[0].content).toBe('task completed')
  receive({ ...event, threadId: 'different-thread' })
  expect(state.loading).toBe(false)
  expect(state.activeThreadId).toBe('original-thread')
})

it('recovers the full reply without stream events and never writes assistant snapshots', async () => {
  const records: AiHistoryRecord[] = []
  const reply: AiChatResult = {
    content: 'complete', reasoningContent: 'plan',
    backgroundNotice: 'Application background-task completion.\n[{"jobId":"finished","status":"completed","stdout":"healthy"}]',
    apiMessages: [{ role: 'assistant', content: 'complete', anthropicContent: [{ type: 'thinking', thinking: 'plan', signature: 'opaque+/==' }, { type: 'text', text: 'complete' }] }],
    usage: { promptTokens: 3000, completionTokens: 300, totalTokens: 3300, cachedPromptTokens: 800, uncachedPromptTokens: 200, requestCount: 2, cacheUsageIncomplete: true },
    toolRuns: [{ id: 't', name: 'grep', args: '{}', content: 'match', status: 'done', isError: false, diffSummary: 'changed', diffPreview: '-old\n+new' }],
    segments: [{ kind: 'reasoning', text: 'plan' }, { kind: 'tool', runId: 't' }, { kind: 'content', text: 'complete' }],
  }
  const invoke = vi.fn(async () => reply)
  vi.stubGlobal('window', { LiteConnect: {
    appendAiSessionHistory: async (_id: string, record: AiHistoryRecord, threadId?: string) => {
      records.push(record)
      expect(threadId).toBe('test-thread')
    },
    onAiChatStream: () => () => {}, // Simulate the UI missing every notification.
    aiChatStream: invoke,
  } })
  const chat = useAiChat()
  const state = chat.getSessionState('projection-test')
  state.activeThreadId = 'test-thread'
  await chat.sendText('projection-test', 'inspect', () => {})
  const assistant = state.messages.at(-1)!
  expect(assistant).toMatchObject({ ...reply, streaming: false })
  expect(records.map(r => r.role)).toEqual(['user'])
  expect(invoke.mock.calls[0]).toEqual(expect.arrayContaining([
    expect.objectContaining({ threadId: 'test-thread', assistantMessageId: assistant.id }),
  ]))
  expect(state.loading).toBe(false)
})


it('routes approvals and aborts by session after recreating the sidebar', async () => {
  const finish = new Map<string, (reply: AiChatResult) => void>()
  const ids = new Map<string, string>()
  const listeners = new Map<string, (event: any) => void>()
  const approve = vi.fn(async () => true)
  const abort = vi.fn(async () => true)
  vi.stubGlobal('window', { LiteConnect: {
    appendAiSessionHistory: async () => {},
    onAiChatStream: (id: string, cb: (event: any) => void) => {
      listeners.set(id, cb)
      return () => listeners.delete(id)
    },
    aiChatStream: (id: string, _messages: unknown, opts: { sessionId: string }) => {
      ids.set(opts.sessionId, id)
      return new Promise<AiChatResult>(resolve => finish.set(opts.sessionId, resolve))
    },
    aiResolveToolApproval: approve,
    aiAbortChatStream: abort,
  } })
  const original = useAiChat()
  const sessions = ['approval-a', 'approval-b']
  for (const session of sessions) original.getSessionState(session).activeThreadId = 'thread'
  const requests = sessions.map(session => original.sendText(session, 'inspect', () => {}))
  await vi.waitFor(() => expect(finish.size).toBe(2))
  listeners.get(ids.get('approval-a')!)!({ type: 'model-status', value: 'waiting' })
  expect(original.getSessionState('approval-a').messages.at(-1)?.activity?.phase).toBe('waiting')
  listeners.get(ids.get('approval-a')!)!({ type: 'reasoning', value: 'actual reasoning' })
  await vi.waitFor(() => expect(original.getSessionState('approval-a').messages.at(-1)?.activity?.phase).toBe('reasoning'))
  for (const id of ids.values()) listeners.get(id)!({ type: 'tool', value: { id: 'same-call', name: 'exec', phase: 'ask', canRememberApproval: true } })
  for (const session of sessions) {
    expect(original.getSessionState(session).messages.at(-1)?.activity?.phase).toBe('approval')
  }
  const recreated = useAiChat()
  expect(recreated.getSessionState('approval-a').messages.at(-1)?.toolRuns?.[0].canRememberApproval).toBe(true)
  await recreated.resolveToolApproval('approval-a', 'same-call', true, true)
  await recreated.resolveToolApproval('approval-b', 'same-call', false)
  expect(approve.mock.calls).toEqual([[ids.get('approval-a'), 'same-call', true, true], [ids.get('approval-b'), 'same-call', false]])
  await recreated.stopGeneration('approval-a')
  expect(abort).toHaveBeenCalledWith(ids.get('approval-a'))
  for (const resolve of finish.values()) resolve({ content: '', aborted: true })
  await Promise.all(requests)
  expect(recreated.getSessionState('approval-a').loading).toBe(false)
  expect(recreated.getSessionState('approval-a').messages.at(-1)?.toolRuns?.[0].status).toBe('aborted')
  await recreated.resolveToolApproval('approval-a', 'same-call', true)
  expect(approve).toHaveBeenCalledTimes(2)
  expect(await recreated.stopGeneration('approval-a')).toBe(false)
})

it.each([true, false])('blocks a late question while stopping and handles abort acceptance %s', async accepted => {
  const sessionId = `question-after-stop-${accepted}`
  let receive!: (event: AiChatStreamPayload) => void
  let finish!: (reply: AiChatResult) => void
  let acknowledge!: (accepted: boolean) => void
  const abort = vi.fn(() => new Promise<boolean>(resolve => { acknowledge = resolve }))
  const answer = vi.fn(async () => true)
  vi.stubGlobal('window', { LiteConnect: {
    appendAiSessionHistory: async () => {},
    onAiChatStream: (_id: string, listener: typeof receive) => { receive = listener; return () => {} },
    aiChatStream: () => new Promise<AiChatResult>(resolve => { finish = resolve }),
    aiAbortChatStream: abort,
    aiAnswerQuestion: answer,
  } })
  const chat = useAiChat()
  const state = chat.getSessionState(sessionId)
  state.activeThreadId = 'thread'
  const reply = chat.sendText(sessionId, 'inspect', () => {})
  await vi.waitFor(() => expect(finish).toBeTypeOf('function'))
  receive({ type: 'reasoning', value: 'Checking the request' })
  await vi.waitFor(() => expect(state.messages.at(-1)?.activity?.phase).toBe('reasoning'))

  const stop = chat.stopGeneration(sessionId)
  expect(state.stoppingRequestId).toBe(state.activeRequestId)
  expect(abort).toHaveBeenCalledWith(state.activeRequestId)
  receive({ type: 'tool', value: { id: 'late-question', name: 'ask_user', phase: 'question', args: '{}' } })
  expect(getAiPendingAction(state)).toBeNull()
  expect(await chat.answerQuestion(sessionId, 'late-question', { cancelled: true })).toBe(false)
  expect(answer).not.toHaveBeenCalled()

  acknowledge(accepted)
  expect(await stop).toBe(accepted)
  expect(getAiPendingAction(state)).toBe(accepted ? null : 'question')
  finish({ content: '', aborted: true })
  await reply
  expect(state.stoppingRequestId).toBeUndefined()
  expect(state.loading).toBe(false)
  expect(state.messages.at(-1)?.toolRuns?.[0].status).toBe('aborted')
})

it('atomically saves an edited user message before resending it', async () => {
  const saved: any[] = []
  const started = vi.fn()
  const stream = vi.fn(async (_id: string, messages: unknown) => {
    expect(messages).toEqual([{ role: 'user', content: 'revised' }])
    return { content: 'new answer' }
  })
  vi.stubGlobal('window', { LiteConnect: {
    getAiSessionStore: async () => ({
      version: 1, activeThreadId: 'edit-thread',
      defaultContextFiles: [],
      threads: [{ id: 'edit-thread', title: 'old', createdAt: 1, updatedAt: 2, messages: [], contextFiles: [] }],
    }),
    aiSaveConversation: async (_id: string, threadId: string, payload: any) => {
      saved.push(payload)
      return {
        activeThreadId: threadId, defaultContextFiles: [],
        threads: [{ id: threadId, title: 'old', createdAt: 1, updatedAt: 2, messageCount: payload.messages.length, active: true }],
      }
    },
    onAiChatStream: () => () => {},
    aiChatStream: stream,
  } })
  const chat = useAiChat()
  const state = chat.getSessionState('edit-success')
  state.activeThreadId = 'edit-thread'
  const user = chat.createMessage('user', 'old')
  state.messages.push(user, chat.createMessage('assistant', 'old answer'))

  expect(await chat.editUserMessageAndResend(
    'edit-success', user.id, 'revised', () => {}, started,
  )).toBe(true)
  expect(started).toHaveBeenCalledOnce()
  expect(saved[0].messages).toHaveLength(1)
  expect(saved[0].messages[0].content).toBe('revised')
  expect(saved[0].invalidateContextCheckpoint).toBe(true)
  expect(state.messages.map(message => message.content)).toEqual(['revised', 'new answer'])
})

it('restores the original turn when saving an edit fails', async () => {
  const stream = vi.fn()
  vi.stubGlobal('window', { LiteConnect: {
    getAiSessionStore: async () => ({
      version: 1, activeThreadId: 'edit-thread',
      defaultContextFiles: [],
      threads: [{ id: 'edit-thread', title: 'old', createdAt: 1, updatedAt: 2, messages: [], contextFiles: [] }],
    }),
    aiSaveConversation: async () => { throw new Error('disk full') },
    onAiChatStream: () => () => {},
    aiChatStream: stream,
  } })
  const chat = useAiChat()
  const state = chat.getSessionState('edit-failure')
  state.activeThreadId = 'edit-thread'
  const user = chat.createMessage('user', 'old')
  const assistant = chat.createMessage('assistant', 'old answer')
  state.messages.push(user, assistant)

  expect(await chat.editUserMessageAndResend(
    'edit-failure', user.id, 'revised', () => {},
  )).toBe(false)
  expect(state.messages).toEqual([user, assistant])
  expect(stream).not.toHaveBeenCalled()
})

it('rolls back regenerate, delete, and clear when history persistence fails', async () => {
  const stream = vi.fn()
  vi.stubGlobal('window', { LiteConnect: {
    getAiSessionStore: async () => ({
      version: 1, activeThreadId: 'thread',
      defaultContextFiles: [],
      threads: [{ id: 'thread', title: 'question', createdAt: 1, updatedAt: 2, messages: [], contextFiles: [] }],
    }),
    aiSaveConversation: async () => { throw new Error('disk full') },
    setAiSessionStore: async () => { throw new Error('disk full') },
    onAiChatStream: () => () => {},
    aiChatStream: stream,
  } })

  const chat = useAiChat()
  const makeState = (sessionId: string) => {
    const state = chat.getSessionState(sessionId)
    state.activeThreadId = 'thread'
    const user = chat.createMessage('user', 'question')
    const assistant = chat.createMessage('assistant', 'answer')
    state.messages.push(user, assistant)
    return { state, user, assistant }
  }

  const regenerate = makeState('regenerate-rollback')
  expect(await chat.regenerateMessage(
    'regenerate-rollback', regenerate.assistant.id, () => {},
  )).toBe(false)
  expect(regenerate.state.messages.map(message => message.content)).toEqual(['question', 'answer'])

  const deletion = makeState('delete-rollback')
  expect(await chat.deleteMessage('delete-rollback', deletion.user.id, () => {})).toBe(false)
  expect(deletion.state.messages.map(message => message.content)).toEqual(['question', 'answer'])

  const clearing = makeState('clear-rollback')
  expect(await chat.clearMessages('clear-rollback', () => {})).toBe(false)
  expect(clearing.state.messages.map(message => message.content)).toEqual(['question', 'answer'])
  expect(stream).not.toHaveBeenCalled()
})
