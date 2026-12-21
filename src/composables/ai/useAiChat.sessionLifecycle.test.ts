import { findAiSessionState, syncAiTerminals } from './chat/sessionState'
import { afterEach, expect, it, vi } from 'vitest'
import type { AiChatStreamPayload, AiSaveConversationPayload, AiSaveConversationResult, AiSessionStore } from '@shared/types/ai'
import { disposeAiSessionState, useAiChat } from './useAiChat'

vi.mock('../../i18n', () => ({ t: (key: string) => key }))
vi.mock('element-plus/es/components/message/index', () => ({ ElMessage: { warning: vi.fn(), error: vi.fn() } }))

const sessions = ['lifecycle-a', 'lifecycle-b', 'lifecycle-direct']
afterEach(() => {
  syncAiTerminals([])
  sessions.forEach(disposeAiSessionState)
  vi.unstubAllGlobals()
})

function setup(options?: Parameters<typeof useAiChat>[0]) {
  let store: AiSessionStore = {
    version: 1, activeThreadId: 'old', defaultContextFiles: [],
    threads: [{ id: 'old', title: 'old conversation', createdAt: 1, updatedAt: 1, contextFiles: [],
      messages: [{ id: 'old-message', role: 'user', content: 'old question', createdAt: 1 }],
      compactionCount: 4 }],
  }
  const clone = <T>(value: T): T => JSON.parse(JSON.stringify(value))
  let nextId = 0
  const create = vi.fn(async () => {
    const id = `fresh-${++nextId}`
    store.threads = store.threads.filter(thread => thread.messages.length > 0)
    store.threads.push({ id, title: '', createdAt: 2, updatedAt: 2, contextFiles: [], messages: [] })
    store.activeThreadId = id
    return clone(store)
  })
  const stream = vi.fn(async () => ({ content: 'new reply' }))
  let listener: ((payload: AiChatStreamPayload) => void) | undefined
  const append = vi.fn(async () => {})
  const summary = (): AiSaveConversationResult => ({
    activeThreadId: store.activeThreadId, defaultContextFiles: store.defaultContextFiles,
    threads: store.threads.map(thread => ({ id: thread.id, title: thread.title, createdAt: thread.createdAt, updatedAt: thread.updatedAt, messageCount: thread.messages.length, active: thread.id === store.activeThreadId })),
  })
  // Mirrors main: replace one thread, activate the saved or selected one, drop empty drafts.
  const save = vi.fn(async (_id: string, threadId: string, payload: AiSaveConversationPayload): Promise<AiSaveConversationResult> => {
    const selectId = payload.selectThreadId
    if (selectId !== undefined && !store.threads.some(thread => thread.id === selectId)) return summary()
    let thread = store.threads.find(item => item.id === threadId)
    if (!thread) {
      thread = { id: threadId, title: '', createdAt: 3, updatedAt: 3, contextFiles: [], messages: [] }
      store.threads.push(thread)
    }
    thread.messages = clone(payload.messages)
    if (payload.toolGroups?.length) thread.toolGroups = clone(payload.toolGroups)
    if (payload.compactionCount) thread.compactionCount = Math.max(payload.compactionCount, thread.compactionCount || 0)
    if (payload.invalidateContextCheckpoint) delete thread.contextCheckpoint
    store.activeThreadId = selectId ?? threadId
    store.threads = store.threads.filter(item => item.messages.length > 0 || item.id === store.activeThreadId)
    const selected = selectId ? store.threads.find(item => item.id === selectId) : undefined
    return { ...summary(), ...(selected ? { thread: clone(selected) } : {}) }
  })
  vi.stubGlobal('window', { LiteConnect: {
    aiCreateConversation: create,
    getAiSessionStore: async () => clone(store),
    setAiSessionStore: async (_id: string, value: AiSessionStore) => { store = clone(value) },
    aiSaveConversation: save,
    appendAiSessionHistory: append,
    onAiChatStream: (_id: string, callback: (payload: AiChatStreamPayload) => void) => {
      listener = callback
      return () => { listener = undefined }
    }, aiChatStream: stream,
  } })
  return { create, save, stream, append, store: () => store, chat: useAiChat(options),
    emit: (payload: AiChatStreamPayload) => listener?.(payload) }
}

it.each(['finish', 'error'] as const)('batches adjacent text and preserves ordered output through %s', async outcome => {
  const { chat, stream, emit } = setup()
  let finish!: (value: { content: string }) => void
  let fail!: (error: Error) => void
  stream.mockReturnValueOnce(new Promise((resolve, reject) => { finish = resolve; fail = reject }))
  const sending = chat.sendText('lifecycle-a', 'check disk space', () => {})
  await vi.waitFor(() => expect(stream).toHaveBeenCalledOnce())
  const reply = chat.getSessionState('lifecycle-a').messages.at(-1)!
  emit({ type: 'reasoning', value: 'Still ' })
  emit({ type: 'reasoning', value: 'checking.' })
  expect(reply.reasoningContent).toBeUndefined()
  await vi.waitFor(() => expect(reply.reasoningContent).toBe('Still checking.'))
  emit({ type: 'content', value: 'Disk ' })
  emit({ type: 'content', value: 'space.' })
  emit({ type: 'tool', value: { id: 'fixture-tool', name: 'fixture', phase: 'done' } })
  expect(reply.content).toBe('Disk space.')
  emit({ type: 'content', value: ' Done.' })
  if (outcome === 'finish') finish({ content: '' })
  else fail(new Error('test disconnect'))
  await sending
  expect(reply.segments).toEqual([
    { kind: 'reasoning', text: 'Still checking.' },
    { kind: 'content', text: 'Disk space.' },
    { kind: 'tool', runId: 'fixture-tool' },
    { kind: 'content', text: ' Done.' },
  ])
  expect(reply.streaming).toBe(false)
})

it('captures the paired terminal directory at submission while keeping the AI session as the target', async () => {
  let directory = '/srv/app'
  const { chat, stream, append } = setup({ cwd: () => directory })
  append.mockImplementationOnce(async () => { directory = '/home/ops' })
  expect(await chat.sendText('lifecycle-a', 'check disk space', () => {})).toBe(true)
  expect(stream).toHaveBeenCalledWith(expect.any(String), expect.any(Array), expect.objectContaining({ sessionId: 'lifecycle-a', cwd: '/srv/app' }))
})

const first = { id: 'lifecycle-a', connectionId: 'prod' }
const second = { id: 'lifecycle-b', connectionId: 'prod' }

it('shares one draft and thread per SSH connection while routing requests to the selected terminal', async () => {
  const { chat, create, stream } = setup({ cwd: id => '/' + id })
  syncAiTerminals([first, second, { id: 'lifecycle-direct', connectionId: 'staging' }])
  await Promise.all([chat.loadHistory(first.id), chat.loadHistory(second.id)])
  expect(create).toHaveBeenCalledOnce()
  const state = chat.getSessionState(first.id)
  chat.saveSessionInput(first.id, 'draft')
  expect(chat.getSessionState(second.id)).toBe(state)
  expect(chat.getSessionState(second.id).input).toBe('draft')
  expect(chat.getSessionState('lifecycle-direct').input).toBe('')
  await chat.switchConversation(second.id, 'old', () => {})
  expect(state.activeThreadId).toBe('old')
  await chat.sendText(second.id, 'check', () => {})
  expect(stream).toHaveBeenCalledWith(expect.any(String), expect.any(Array),
    expect.objectContaining({ sessionId: second.id, threadId: 'old', cwd: '/' + second.id }))
  expect(state.messages.at(-1)?.content).toBe('new reply')
  await chat.startNewConversation(first.id, () => {})
  expect(chat.getSessionState(second.id).messages).toEqual([])
})

it('keeps an ongoing reply when its terminal closes and releases state on last close', async () => {
  const { chat, stream } = setup()
  syncAiTerminals([first])
  let finish!: (value: { content: string }) => void
  stream.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  const sending = chat.sendText(first.id, 'check', () => {})
  await vi.waitFor(() => expect(stream).toHaveBeenCalledOnce())
  syncAiTerminals([first, second])
  syncAiTerminals([second])
  const state = chat.getSessionState(second.id)
  expect(state.loading).toBe(true)
  finish({ content: 'done' })
  await sending
  expect(state.loading).toBe(false)
  expect(state.messages.at(-1)?.content).toBe('done')
  expect(findAiSessionState(first.id)).toBeUndefined()
  syncAiTerminals([])
  expect(findAiSessionState(second.id)).toBeUndefined()
})

it('starts independent connections blank, initializes once and retains shared host history', async () => {
  const { chat, create, store } = setup()
  const firstLoads = await Promise.all([chat.loadHistory('lifecycle-a'), chat.loadHistory('lifecycle-a')])
  expect(firstLoads).toEqual([[], []])
  expect(create).toHaveBeenCalledTimes(1)
  const a = chat.getSessionState('lifecycle-a')
  const aThread = a.activeThreadId
  expect(a.compactionCount).toBe(0)
  expect(a.threads.some(thread => thread.id === 'old')).toBe(true)
  a.input = 'unsent draft'
  await chat.loadHistory('lifecycle-b')
  expect(chat.getSessionState('lifecycle-b').activeThreadId).not.toBe(aThread)
  // B pruned A's empty draft from disk. Reopening A must preserve its identity.
  expect(store().threads.some(thread => thread.id === aThread)).toBe(false)
  expect(await chat.loadHistory('lifecycle-a')).toEqual([])
  expect(a.activeThreadId).toBe(aThread)
  expect(a.input).toBe('unsent draft')
  expect(create).toHaveBeenCalledTimes(2)
  expect(store().threads.find(thread => thread.id === 'old')!.messages[0].content).toBe('old question')
  expect(await chat.switchConversation('lifecycle-a', 'old', () => {})).toBe(true)
  expect(a.messages.map(message => message.content)).toEqual(['old question'])
  expect(a.compactionCount).toBe(4)
})

it('keeps an existing window on its selected conversation when host history points elsewhere', async () => {
  const { chat, store } = setup()
  await chat.loadHistory('lifecycle-a')
  await chat.switchConversation('lifecycle-a', 'old', () => {})
  await chat.loadHistory('lifecycle-b')
  expect(store().activeThreadId).not.toBe('old')
  expect((await chat.loadHistory('lifecycle-a')).map(message => message.content)).toEqual(['old question'])
  expect(chat.getSessionState('lifecycle-a').activeThreadId).toBe('old')
})

it('marks a thread switch pending until its storage request completes', async () => {
  const { chat, save } = setup()
  await chat.loadHistory('lifecycle-a')
  const state = chat.getSessionState('lifecycle-a')
  const original = state.activeThreadId
  let rejectSave!: (error: Error) => void
  save.mockReturnValueOnce(new Promise((_resolve, reject) => { rejectSave = reject }))
  const switching = chat.switchConversation('lifecycle-a', 'old', () => {})
  expect(state.threadChangePending).toBe(true)
  expect(state.activeThreadId).toBe(original)
  rejectSave(new Error('store unavailable'))
  expect(await switching).toBe(false)
  expect(state.threadChangePending).toBe(false)
  expect(state.activeThreadId).toBe(original)
  expect(await chat.switchConversation('lifecycle-a', 'old', () => {})).toBe(true)
  expect(state.activeThreadId).toBe('old')
})

it('initializes a fresh thread before sending without a mounted sidebar', async () => {
  const { chat, create, stream, append } = setup()
  expect(await chat.sendText('lifecycle-direct', 'new question', () => {})).toBe(true)
  expect(create).toHaveBeenCalledOnce()
  expect(append.mock.calls[0]).toEqual([
    'lifecycle-direct', expect.objectContaining({ content: 'new question' }), 'fresh-1',
  ])
  expect(stream.mock.calls[0]).toEqual(expect.arrayContaining([
    [{ role: 'user', content: 'new question' }], expect.objectContaining({ threadId: 'fresh-1' }),
  ]))
})

it('restores conversation capabilities and resets them when starting a new conversation', async () => {
  const { chat, store } = setup()
  store().threads[0].toolGroups = ['file_transfer']
  await chat.loadHistory('lifecycle-a')
  const state = chat.getSessionState('lifecycle-a')
  expect(state.toolGroups).toEqual([])
  await chat.switchConversation('lifecycle-a', 'old', () => {})
  expect(state.toolGroups).toEqual(['file_transfer'])
  await chat.startNewConversation('lifecycle-a', () => {})
  expect(state.toolGroups).toEqual([])
  expect(store().threads.find(thread => thread.id === 'old')?.toolGroups).toEqual(['file_transfer'])
  await chat.switchConversation('lifecycle-a', 'old', () => {})
  expect(state.toolGroups).toEqual(['file_transfer'])
  await chat.clearAllConversations('lifecycle-a', () => {})
  expect(state.toolGroups).toEqual([])
})
