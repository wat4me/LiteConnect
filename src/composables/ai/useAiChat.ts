import { ElMessage } from 'element-plus/es/components/message/index'
import type {
  AiChatStreamPayload, AiConversationThread, AiConversationContextFile,
  AiConversationHistoryAction, AiConversationHistoryTarget, AiConversationMetadataPatch,
  AiSessionStore, AiToolRun, AiImageAttachment,
} from '@shared/types/ai'
import type { AiApprovalRemember } from '@shared/aiToolPolicy'
import type { AiSessionState, ChatItem } from '@/domain/ai/chat'
import { t } from '@/i18n'
import { flattenConversationForApi } from '@shared/aiMessages'
import type { AiUserAnswer } from '@shared/aiQuestions'
import { assertAiImageCapability, normalizeAiImages } from '@shared/aiImages'
import { normalizeAiCompactionCount } from '@shared/aiCompaction'
import { aiToolGroupsFromHistory, normalizeAiToolGroups } from '@shared/aiToolCatalog'
import { notifyAiReplyComplete, onAiReplyComplete } from './aiReplyEvents'
import { syncAiApprovalPending } from './useAiApprovalHint'
import { appendTextSegment, ensureToolSegments } from '@/utils/ai/chatSegments'
import { discardAiStreamText } from '@shared/aiStreamText'
import { getSftpListedCwd } from '@/utils/sftp/sftpListedCwd'
import { advanceChatActivity } from '@/utils/ai/chatActivity'
import { getAiPendingAction } from '@/utils/ai/pendingAction'
import {
  sanitizeAiErrorMessage, createMessage, plainUsage, toHistoryRecord, fromHistoryRecord,
  plainToolRuns, plainSegments, plainApiMessages, cloneForIpc,
} from '@/utils/ai/chatHistoryProjection'
import {
  aiTerminalIds, getAiSessionState, findAiSessionState, releaseAiSessionState,
  closeContextCompressionNotice, setContextCompressionNotice,
} from './chat/sessionState'
import { settings, refreshAiSettings, replaceAiSettings, useAiModelSelection } from './chat/settings'
import { clearAiQuestionDrafts, getAiQuestionDraft, pruneAiQuestionDrafts } from './chat/questionDrafts'
import {
  createThreadId, syncThreadSummaries, applyThreadMessages, applyConversationSummary, conversationPayload,
  persistActiveThread, persistMessage, loadHistory,
} from './chat/history'

export { aiTerminalIds, syncAiTerminals, disposeAiSessionState, listAiResourceUsage } from './chat/sessionState'

const backgroundSubscriptions = new WeakSet<object>()
const STREAM_TEXT_BATCH_MS = 32
const resolvingToolApprovals = new Set<string>()
const resolvingQuestions = new Set<string>()

/** Public command facade; session ownership, persistence and IPC projection live below it. */
export function useAiChat(options?: { cwd?: (sessionId: string) => string | undefined }) {
  const { activeProvider, displayModelName, activeContextWindowTokens } = useAiModelSelection()
  function cwdForSession(sessionId: string): string | undefined {
    const cwd = (options?.cwd?.(sessionId) ?? getSftpListedCwd(sessionId)).trim()
    if (!cwd.startsWith('/') || cwd.length > 4096 || /[\0\r\n]/.test(cwd)) return undefined
    return cwd
  }

  function onReplyComplete(cb: (sessionId: string) => void): () => void {
    return onAiReplyComplete(cb)
  }

  async function resolveToolApproval(sessionId: string, runId: string, approved: boolean, remember: AiApprovalRemember = false): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    const activeRequestId = state.activeRequestId
    const approvalKey = `${activeRequestId || ''}:${runId}`
    if (resolvingToolApprovals.has(approvalKey)) return false
    if (!activeRequestId || state.stoppingRequestId || !state.loading || !state.messages.some(message =>
      message.streaming && message.toolRuns?.some(run => run.id === runId && run.status === 'ask'),
    )) return false
    resolvingToolApprovals.add(approvalKey)
    try {
      const resolved = remember
        ? await window.LiteConnect.aiResolveToolApproval(activeRequestId, runId, approved, remember)
        : await window.LiteConnect.aiResolveToolApproval(activeRequestId, runId, approved)
      if (!resolved) return false
      for (const message of state.messages) {
        const run = message.toolRuns?.find(item => item.id === runId && item.status === 'ask')
        if (!run) continue
        run.status = approved ? 'running' : 'denied'
        if (!approved) run.isError = true
        break
      }
      refreshApprovalPending(sessionId)
      return true
    } catch {
      /* stream may have ended */
      return false
    } finally {
      resolvingToolApprovals.delete(approvalKey)
    }
  }

  async function stopGeneration(sessionId: string): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    const activeRequestId = state.activeRequestId
    if (!activeRequestId) return false
    if (state.stoppingRequestId === activeRequestId) return true
    state.stoppingRequestId = activeRequestId
    refreshApprovalPending(sessionId)
    try {
      if (await window.LiteConnect.aiAbortChatStream(activeRequestId)) return true
    } catch {
      /* A rejected IPC gets the same retry path as an unaccepted abort. */
    }
    if (state.stoppingRequestId === activeRequestId) {
      state.stoppingRequestId = undefined
      refreshApprovalPending(sessionId)
    }
    return false
  }

  async function answerQuestion(sessionId: string, runId: string, answer: AiUserAnswer): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    const requestId = state.activeRequestId
    if (!requestId || state.stoppingRequestId || !state.loading || !state.messages.some(message => message.streaming && message.toolRuns?.some(run => run.id === runId && run.status === 'question'))) return false
    const key = JSON.stringify([requestId, runId])
    if (resolvingQuestions.has(key)) return false
    resolvingQuestions.add(key)
    try {
      const resolved = await window.LiteConnect.aiAnswerQuestion(requestId, runId, cloneForIpc(answer))
      if (resolved && state.activeRequestId === requestId) {
        for (const message of state.messages) {
          const run = message.toolRuns?.find(item => item.id === runId && item.status === 'question')
          if (run) run.status = 'running'
        }
        refreshApprovalPending(sessionId)
      }
      return resolved
    } catch { return false }
    finally { resolvingQuestions.delete(key) }
  }

  function refreshApprovalPending(sessionId: string) {
    const state = getAiSessionState(sessionId)
    pruneAiQuestionDrafts(state)
    const ids = aiTerminalIds(sessionId)
    const pending = getAiPendingAction(state)
    ids.forEach((id, index) => syncAiApprovalPending(id, index === 0 ? pending : false))
  }

  function setSessionLoading(sessionId: string, value: boolean) {
    const state = getAiSessionState(sessionId)
    if (value) state.contextPressure = undefined
    else state.stoppingRequestId = undefined
    state.loading = value
    refreshApprovalPending(sessionId)
  }

  function handleContextCompaction(sessionId: string, payload: Extract<AiChatStreamPayload, { type: 'compaction' }>, manual = false) {
    const state = getAiSessionState(sessionId)
    const before = Math.max(0, Math.round(payload.value.beforeTokens / payload.value.budgetTokens * 100))
    if (payload.value.phase === 'start') {
      closeContextCompressionNotice(sessionId)
      setContextCompressionNotice(sessionId, ElMessage.info({ message: t('ai.contextCompressionStarted', { before }), duration: 0, showClose: true }))
    } else {
      closeContextCompressionNotice(sessionId)
      if (payload.value.phase === 'failed') ElMessage.warning(t(manual ? 'ai.contextManualCompressionFailed' : 'ai.contextCompressionFailed'))
      else {
        if (payload.value.compactionCount) state.compactionCount = Math.max(state.compactionCount, payload.value.compactionCount)
        const after = Math.max(0, Math.round((payload.value.afterTokens || 0) / payload.value.budgetTokens * 100))
        if (payload.value.afterTokens !== undefined && payload.value.afterTokens < payload.value.beforeTokens) ElMessage.success(t('ai.contextCompressionDone', { before, after }))
        const threadId = state.activeThreadId
        void window.LiteConnect.getAiSessionStore(sessionId).then(store => {
          if (state.activeThreadId !== threadId) return
          const thread = store.threads.find(item => item.id === threadId)
          state.contextCheckpoint = thread?.contextCheckpoint
          state.compactionCount = Math.max(state.compactionCount, normalizeAiCompactionCount(thread?.compactionCount))
        }).catch(() => {})
      }
    }
  }

  async function compactContext(sessionId: string): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    if (state.loading || !state.activeThreadId) return false
    const threadId = state.activeThreadId
    const requestId = `ai-compact-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`
    let failed = false
    setSessionLoading(sessionId, true)
    state.contextPressure = undefined
    state.activeRequestId = requestId
    const unsubscribe = window.LiteConnect.onAiChatStream(requestId, payload => {
      if (payload.type === 'context-pressure') state.contextPressure = payload.value
      if (payload.type === 'compaction') {
        failed ||= payload.value.phase === 'failed'
        handleContextCompaction(sessionId, payload, true)
      }
    })
    try {
      const result = await window.LiteConnect.aiChatStream(requestId, [], {
        sessionId, threadId, compactOnly: true, assistantMessageId: requestId, createdAt: Date.now(), cwd: cwdForSession(sessionId),
      })
      if (state.activeThreadId === threadId) {
        state.contextCheckpoint = result.contextCheckpoint
        state.contextPressure = result.contextPressure
        state.compactionCount = Math.max(state.compactionCount, normalizeAiCompactionCount(result.contextCheckpoint?.compactionCount))
      }
      if (!result.contextCompacted && !failed) ElMessage.info(t('ai.contextNothingToCompact'))
      return result.contextCompacted === true
    } catch (error: any) {
      ElMessage.warning(sanitizeAiErrorMessage(error?.message || t('ai.requestFailed')))
      return false
    } finally {
      unsubscribe()
      closeContextCompressionNotice(sessionId)
      state.activeRequestId = null
      setSessionLoading(sessionId, false)
      if (state.disposeAfterReply) releaseAiSessionState(sessionId)
    }
  }

  async function ensureAssistantReply(
    sessionId: string,
    onUpdate: (messages: ChatItem[]) => void,
    cwd: string | undefined,
    requestOptions?: { knowledgeWriteOnce?: boolean },
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    if (state.loading) {
      ElMessage.warning(t('ai.busy'))
      return false
    }

    const requestMessages = cloneForIpc(flattenConversationForApi(state.messages))

    if (!requestMessages.some((message) => message.role === 'user')) {
      ElMessage.warning(t('ai.needUserMessage'))
      return false
    }

    setSessionLoading(sessionId, true)

    const assistantMessage = createMessage('assistant', '', false, { streaming: true })
    assistantMessage.status = 'running'
    assistantMessage.activity = { phase: 'requesting', phaseStartedAt: Date.now(), lastActivityAt: Date.now() }
    assistantMessage.segments = []
    assistantMessage.toolRuns = []
    state.messages.push(assistantMessage)
    onUpdate(state.messages)
    const assistantIndex = state.messages.length - 1

    const getAssistantMessage = () => state.messages[assistantIndex] || assistantMessage
    const updateAssistantMessage = (patch: Partial<ChatItem>) => {
      const current = getAssistantMessage()
      Object.assign(current, patch)
      if (patch.toolRuns) refreshApprovalPending(sessionId)
    }

    type TextPayload = Extract<AiChatStreamPayload, { type: 'content' | 'reasoning' }>
    let pendingText: TextPayload | undefined
    let lastTextAt = 0
    let textTimer: ReturnType<typeof setTimeout> | undefined
    function flushText() {
      if (textTimer !== undefined) clearTimeout(textTimer)
      textTimer = undefined
      if (!pendingText) return
      const payload = pendingText
      pendingText = undefined
      const current = getAssistantMessage()
      if (payload.type === 'content') current.content += payload.value
      else current.reasoningContent = (current.reasoningContent || '') + payload.value
      current.segments ??= []
      appendTextSegment(current.segments, payload.type, payload.value)
      if (current.activity) current.activity = advanceChatActivity(current.activity, payload, lastTextAt, current.toolRuns)
    }

    let activeStreamUnsubscribe: (() => void) | null = null
    try {
      const requestId = `ai-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`
      state.activeRequestId = requestId
      activeStreamUnsubscribe = window.LiteConnect.onAiChatStream(requestId, (payload: AiChatStreamPayload) => {
        if (payload.type === 'content' || payload.type === 'reasoning') {
          if (!payload.value) return
          if (pendingText && pendingText.type !== payload.type) flushText()
          if (pendingText) pendingText.value += payload.value
          else pendingText = { ...payload }
          lastTextAt = Date.now()
          // Let scrolling and rendering share frame time during bursts of IPC events.
          textTimer ??= setTimeout(flushText, STREAM_TEXT_BATCH_MS)
          return
        }
        // Preserve the order of text, tool cards, and activity transitions.
        flushText()
        const current = getAssistantMessage()
        if (payload.type === 'usage') {
          current.usage = plainUsage(payload.value)
        } else if (payload.type === 'model-retry' && payload.value.discard) {
          discardAiStreamText(current, payload.value.discard)
        } else if (payload.type === 'context-pressure') {
          state.contextPressure = payload.value
        } else if (payload.type === 'compaction') {
          handleContextCompaction(sessionId, payload)
        } else if (payload.type === 'tool') {
          const incoming = payload.value
          if (!current.toolRuns) current.toolRuns = []
          const runs = current.toolRuns
          const idx = runs.findIndex((r) => r.id === incoming.id)
          const status =
            incoming.status ||
            (incoming.phase === 'start' ? 'running' : incoming.phase === 'done' ? 'done' : incoming.phase)
          const prev = idx >= 0 ? runs[idx] : undefined
          const nextRun: AiToolRun = {
            id: incoming.id,
            name: incoming.name || prev?.name || '',
            args: incoming.args ?? prev?.args ?? '',
            content: incoming.content ?? prev?.content ?? '',
            isError:
              incoming.isError === true ||
              incoming.phase === 'denied' ||
              incoming.phase === 'blocked' ||
              incoming.phase === 'reclassify',
            status,
            risk: incoming.risk ?? prev?.risk,
            jobIds: incoming.jobIds ?? prev?.jobIds,
            target: incoming.target ?? prev?.target,
            reason: incoming.reason ?? prev?.reason,
            canRememberApproval: status === 'ask' ? incoming.canRememberApproval : undefined,
            directoryApproval: status === 'ask' ? incoming.directoryApproval : undefined,
            // Kept for later phases so the card keeps showing what was approved.
            diffSummary: incoming.diffSummary ?? prev?.diffSummary,
            diffPreview: incoming.diffPreview ?? prev?.diffPreview,
          }
          if (idx >= 0) Object.assign(runs[idx], nextRun)
          else runs.push(nextRun)
          state.toolGroups = normalizeAiToolGroups([...normalizeAiToolGroups(state.toolGroups), ...aiToolGroupsFromHistory([current])])
          if (!current.segments) current.segments = []
          ensureToolSegments(current.segments, runs)
          refreshApprovalPending(sessionId)
        }
        if (current.activity) {
          current.activity = advanceChatActivity(current.activity, payload, Date.now(), current.toolRuns)
        }
      })

      try {
        const reply = await window.LiteConnect.aiChatStream(requestId, requestMessages, {
          sessionId,
          threadId: state.activeThreadId,
          assistantMessageId: assistantMessage.id,
          createdAt: assistantMessage.createdAt,
          cwd,
          ...(requestOptions?.knowledgeWriteOnce ? { knowledgeWriteOnce: true } : {}),
        })
        flushText()
        const current = getAssistantMessage()
        const aborted = !!(reply as any)?.aborted
        const finalToolRuns = plainToolRuns(reply.toolRuns || current.toolRuns)
        const finalApiMessages = plainApiMessages(reply.apiMessages || current.apiMessages)
        state.contextCheckpoint = reply.contextCheckpoint
        state.compactionCount = Math.max(state.compactionCount, normalizeAiCompactionCount(reply.contextCheckpoint?.compactionCount))
        updateAssistantMessage({
          content: reply.content || current.content || (aborted ? t('ai.stopped') : ''),
          backgroundNotice: reply.backgroundNotice || current.backgroundNotice,
          completedAt: reply.completedAt || Date.now(),
          reasoningContent: reply.reasoningContent || current.reasoningContent,
          usage: plainUsage(reply.usage || current.usage),
          toolRuns: finalToolRuns,
          segments: plainSegments(reply.segments) || ensureToolSegments(current.segments, finalToolRuns),
          apiMessages: finalApiMessages,
          error: reply.error === true,
          failure: reply.failure,
          status: aborted ? 'aborted' : reply.error === true ? 'error' : 'completed',
        })
      } finally {
        activeStreamUnsubscribe?.()
        flushText()
        activeStreamUnsubscribe = null
        state.activeRequestId = null
      }
    } catch (err: any) {
      // Transport/storage failures are shown locally; main owns all assistant writes.
      const detail = sanitizeAiErrorMessage(err?.message || '') || t('ai.requestFailed')
      updateAssistantMessage({
        completedAt: Date.now(),
        error: true,
        failure: { kind: 'other', detail },
        status: 'error',
      })
    } finally {
      closeContextCompressionNotice(sessionId)
      activeStreamUnsubscribe?.()
      activeStreamUnsubscribe = null
      state.activeRequestId = null
      const finalAssistant = getAssistantMessage()
      for (const run of finalAssistant.toolRuns || []) {
        if (run.status === 'question') {
          run.status = 'aborted'
          run.content = 'QUESTION_CANCELLED: The request ended without a user answer.'
        } else if (run.status === 'ask' || (run.status === 'running' && finalAssistant.status === 'aborted')) {
          run.status = finalAssistant.status === 'aborted' ? 'aborted' : 'denied'
          run.isError = true
        }
      }
      updateAssistantMessage({ completedAt: finalAssistant.completedAt || Date.now(), streaming: false })
      setSessionLoading(sessionId, false)
      const summary = state.threads.find(thread => thread.id === state.activeThreadId)
      if (summary) {
        summary.messageCount = state.messages.length
        summary.updatedAt = Date.now()
      }
      if (state.disposeAfterReply) releaseAiSessionState(sessionId)
    }
    notifyAiReplyComplete(sessionId)
    return true
  }

  async function sendText(
    sessionId: string,
    text: string,
    onUpdate: (messages: ChatItem[]) => void,
    attachments?: AiImageAttachment[],
    requestOptions?: { knowledgeWriteOnce?: boolean; continuesReplyId?: string },
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    const cwd = cwdForSession(sessionId)
    const content = text.trim()
    const images = normalizeAiImages(attachments, t)
    if (!content && !images?.length) return false
    if (images?.length) {
      assertAiImageCapability([{ role: 'user', content, images }], activeProvider.value?.models.find(model => model.id === displayModelName.value)?.supportsImages, t)
    }
    if (state.loading || state.threadChangePending) {
      ElMessage.warning(t('ai.busy'))
      return false
    }

    // Ensure there is an active thread before first message
    if (!state.activeThreadId) {
      await loadHistory(sessionId)
      if (!state.loaded || !state.activeThreadId) return false
    }

    if (state.persisting || state.loading || state.threadChangePending || findAiSessionState(sessionId) !== state) return false
    const userMessage = createMessage('user', content)
    if (requestOptions?.continuesReplyId) userMessage.continuesReplyId = requestOptions.continuesReplyId
    if (images) userMessage.images = JSON.parse(JSON.stringify(images))
    state.messages.push(userMessage)
    onUpdate(state.messages)
    state.persisting = true
    try {
      await persistMessage(sessionId, userMessage, state.activeThreadId)
    } catch (err: any) {
      const index = state.messages.findIndex((message) => message.id === userMessage.id)
      if (index >= 0) state.messages.splice(index, 1)
      onUpdate(state.messages)
      ElMessage.error(sanitizeAiErrorMessage(err?.message || t('ai.requestFailed')))
      return false
    } finally {
      state.persisting = false
    }
    if (findAiSessionState(sessionId) !== state) return false
    return ensureAssistantReply(sessionId, onUpdate, cwd, requestOptions)
  }

  async function regenerateMessage(
    sessionId: string,
    assistantMessageId: string,
    onUpdate: (messages: ChatItem[]) => void
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    const cwd = cwdForSession(sessionId)
    if (state.loading) {
      ElMessage.warning(t('ai.busy'))
      return false
    }

    const index = state.messages.findIndex((m) => m.id === assistantMessageId)
    if (index < 0) return false
    const target = state.messages[index]
    if (target.role !== 'assistant') return false
    let lastAssistantIndex = -1
    for (let i = state.messages.length - 1; i >= 0; i--) {
      if (state.messages[i].role === 'assistant') {
        lastAssistantIndex = i
        break
      }
    }
    if (index !== lastAssistantIndex || index !== state.messages.length - 1) return false

    // Keep messages before this assistant reply, then re-request.
    const removed = state.messages.slice(index)
    state.messages.splice(index, state.messages.length - index)
    onUpdate(state.messages)
    if (!await persistActiveThread(sessionId, true)) {
      state.messages.splice(index, state.messages.length - index, ...removed)
      onUpdate(state.messages)
      ElMessage.warning(t('ai.historySaveFailed'))
      return false
    }
    return ensureAssistantReply(sessionId, onUpdate, cwd)
  }

  async function retryMessage(
    sessionId: string,
    messageId: string,
    onUpdate: (messages: ChatItem[]) => void
  ): Promise<boolean> {
    const last = getAiSessionState(sessionId).messages.at(-1)
    if (last?.id === messageId && last.role === 'assistant' && (last.error || last.status === 'error' || last.status === 'aborted')
      && (last.content.trim() || last.toolRuns?.length)) {
      return sendText(sessionId, t('ai.continueInterruptedPrompt'), onUpdate, undefined, { continuesReplyId: messageId })
    }
    return regenerateMessage(sessionId, messageId, onUpdate)
  }

  /**
   * Edit a user message inline and resend: remove it and everything after, then re-request.
   * Only the LAST user message may be edited — editing an older turn would silently
   * discard the whole conversation after it.
   */
  async function editUserMessageAndResend(
    sessionId: string,
    userMessageId: string,
    newText: string,
    onUpdate: (messages: ChatItem[]) => void,
    onPersisted?: () => void,
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    const cwd = cwdForSession(sessionId)
    if (state.loading) {
      ElMessage.warning(t('ai.busy'))
      return false
    }
    const index = state.messages.findIndex((m) => m.id === userMessageId)
    if (index < 0) return false
    if (state.messages[index].role !== 'user') return false

    let lastUserIndex = -1
    for (let i = state.messages.length - 1; i >= 0; i--) {
      if (state.messages[i].role === 'user') {
        lastUserIndex = i
        break
      }
    }
    if (index !== lastUserIndex) return false

    const content = newText.trim()
    if (!content && !state.messages[index].images?.length) return false

    const removed = state.messages.slice(index)
    const edited: ChatItem = { ...state.messages[index], content, createdAt: Date.now() }
    state.messages.splice(index, state.messages.length - index, edited)
    onUpdate(state.messages)
    if (!await persistActiveThread(sessionId, true)) {
      state.messages.splice(index, state.messages.length - index, ...removed)
      onUpdate(state.messages)
      return false
    }
    onPersisted?.()
    return ensureAssistantReply(sessionId, onUpdate, cwd)
  }

  async function deleteMessage(
    sessionId: string,
    messageId: string,
    onUpdate: (messages: ChatItem[]) => void
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    if (state.loading) {
      ElMessage.warning(t('ai.busy'))
      return false
    }
    const index = state.messages.findIndex((m) => m.id === messageId)
    if (index < 0) return false

    const target = state.messages[index]
    let removeCount = 1
    // Deleting a user message also drops the following assistant reply (one turn)
    if (target.role === 'user' && state.messages[index + 1]?.role === 'assistant') {
      removeCount = 2
    }
    const removed = state.messages.slice(index, index + removeCount)
    state.messages.splice(index, removeCount)
    onUpdate(state.messages)
    if (!await persistActiveThread(sessionId, true)) {
      state.messages.splice(index, 0, ...removed)
      onUpdate(state.messages)
      ElMessage.warning(t('ai.historySaveFailed'))
      return false
    }
    return true
  }

  async function updateConversation(
    sessionId: string,
    threadId: string,
    patch: AiConversationMetadataPatch,
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    try {
      const store = await window.LiteConnect.aiUpdateConversation(sessionId, threadId, patch)
      if (patch.customTitle !== undefined || patch.pinned !== undefined) syncThreadSummaries(state, store)
      if (patch.openAiProtocol !== undefined && state.activeThreadId === threadId) {
        state.openAiProtocol = store.threads.find(thread => thread.id === threadId)?.openAiProtocol
      }
      return true
    } catch (err: any) {
      ElMessage.warning(err?.message || t('ai.historySaveFailed'))
      return false
    }
  }

  async function startNewConversation(
    sessionId: string,
    onUpdate: (messages: ChatItem[]) => void
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    if (state.loading || state.threadChangePending) {
      ElMessage.warning(t('ai.busy'))
      return false
    }

    if (state.messages.length === 0) {
      ElMessage.info(t('ai.alreadyNewConversation'))
      return false
    }

    const leavingThreadId = state.activeThreadId
    const localSummary = state.threads.find((t) => t.id === leavingThreadId)
    const messages = state.messages
      .filter((m) => !m.streaming)
      .map(toHistoryRecord)

    state.threadChangePending = true
    try {
      // Main process: under write lock, flush messages + abort title HTTP + push empty thread
      // cloneForIpc: messages/usage may still carry Vue Proxies if read from reactive state
      const store = await window.LiteConnect.aiCreateConversation(
        sessionId,
        cloneForIpc({
          threadId: leavingThreadId || undefined,
          messages,
          title: localSummary?.title || undefined,
        }),
      )

      const active = store.threads.find((t) => t.id === store.activeThreadId) || store.threads[0]
      state.activeThreadId = active?.id || ''
      state.draftImages = []
      applyThreadMessages(state, active)
      syncThreadSummaries(state, store)
      onUpdate(state.messages)
      return true
    } catch (err: any) {
      ElMessage.warning(err?.message || t('ai.newConversationFailed'))
      return false
    } finally {
      state.threadChangePending = false
    }
  }

  async function switchConversation(
    sessionId: string,
    threadId: string,
    onUpdate: (messages: ChatItem[]) => void
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    if (state.loading || state.threadChangePending) {
      ElMessage.warning(t('ai.busy'))
      return false
    }
    if (threadId === state.activeThreadId) return true

    // One main-process step saves the current thread, selects the target and
    // returns it with image data; the renderer never round-trips the whole store.
    if (!state.activeThreadId) state.activeThreadId = createThreadId()
    state.threadChangePending = true
    try {
      const result = await window.LiteConnect.aiSaveConversation(
        sessionId,
        state.activeThreadId,
        cloneForIpc(conversationPayload(state, false, threadId)),
      )
      if (!result.thread) {
        ElMessage.warning(t('ai.conversationNotFound'))
        return false
      }

      state.activeThreadId = threadId
      state.draftImages = []
      applyThreadMessages(state, result.thread)
      applyConversationSummary(state, result)
      onUpdate(state.messages)
      return true
    } catch (err: any) {
      ElMessage.warning(err?.message || t('ai.switchConversationFailed'))
      return false
    } finally {
      state.threadChangePending = false
    }
  }

  async function deleteConversation(
    sessionId: string,
    threadId: string,
    onUpdate: (messages: ChatItem[]) => void
  ): Promise<boolean> {
    return changeConversationHistory({ sessionId }, threadId, 'delete', sessionId, onUpdate)
  }

  async function changeConversationHistory(
    target: AiConversationHistoryTarget,
    threadId: string,
    action: AiConversationHistoryAction,
    sessionId?: string,
    onUpdate?: (messages: ChatItem[]) => void,
  ): Promise<boolean> {
    const state = sessionId ? findAiSessionState(sessionId) : undefined
    if (state?.loading || state?.threadChangePending || state?.persisting) {
      ElMessage.warning(t('ai.busy'))
      return false
    }
    if (state) state.threadChangePending = true
    try {
      const result = await window.LiteConnect.aiChangeConversationHistory(target, threadId, action)
      if (state?.loaded && sessionId) {
        const localActive = state.activeThreadId
        if (localActive === threadId && action !== 'restore') {
          const replacement = result.thread ?? (await window.LiteConnect.getAiSessionStore(sessionId))
            .threads.find(item => item.id === result.activeThreadId)
          state.draftImages = []
          applyThreadMessages(state, replacement)
          applyConversationSummary(state, result)
        } else {
          // The persisted active thread may have changed in another window.
          applyConversationSummary(state, { ...result, activeThreadId: localActive || result.activeThreadId })
        }
        onUpdate?.(state.messages)
      }
      return true
    } catch (err: any) {
      ElMessage.warning(err?.message || t(action === 'delete' ? 'ai.deleteHistoryFailed' : 'ai.historySaveFailed'))
      return false
    } finally {
      if (state) state.threadChangePending = false
    }
  }

  async function clearAllConversations(
    sessionId: string,
    onUpdate: (messages: ChatItem[]) => void
  ): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    if (state.loading) {
      ElMessage.warning(t('ai.busy'))
      return false
    }

    let defaultContextFiles: AiConversationContextFile[]
    try {
      const saved = await window.LiteConnect.getAiSessionStore(sessionId)
      defaultContextFiles = saved.defaultContextFiles
    } catch (err: any) {
      ElMessage.warning(err?.message || t('ai.clearHistoryFailed'))
      return false
    }

    const empty: AiConversationThread = {
      id: createThreadId(),
      title: '',
      createdAt: Date.now(),
      updatedAt: Date.now(),
      messages: [],
      contextFiles: [],
    }
    const store: AiSessionStore = {
      version: 1,
      activeThreadId: empty.id,
      threads: [empty],
      defaultContextFiles,
    }

    try {
      await window.LiteConnect.setAiSessionStore(sessionId, cloneForIpc(store))
    } catch (err: any) {
      ElMessage.warning(err?.message || t('ai.clearHistoryFailed'))
      return false
    }

    state.activeThreadId = empty.id
    state.draftImages = []
    applyThreadMessages(state, empty)
    syncThreadSummaries(state, store)
    onUpdate(state.messages)
    return true
  }

  async function clearMessages(sessionId: string, onUpdate: (messages: ChatItem[]) => void): Promise<boolean> {
    const state = getAiSessionState(sessionId)
    if (state.loading) {
      ElMessage.warning(t('ai.busy'))
      return false
    }
    const threadId = state.activeThreadId
    if (!threadId) return false
    try {
      const store = await window.LiteConnect.getAiSessionStore(sessionId)
      if (state.activeThreadId !== threadId || state.loading) return false
      const thread = store.threads.find(item => item.id === threadId)
      if (!thread || thread.archived) throw new Error(t('ai.clearConversationFailed'))
      thread.messages = []
      thread.title = thread.customTitle || ''
      thread.updatedAt = Date.now()
      thread.toolGroups = []
      thread.compactionCount = 0
      delete thread.contextCheckpoint
      // Keep the host store's other threads and active selection as read.
      // Only update the originating thread; a later UI selection must survive.
      await window.LiteConnect.setAiSessionStore(sessionId, cloneForIpc(store))
      clearAiQuestionDrafts(state, threadId)
      if (state.activeThreadId === threadId) {
        state.messages.splice(0, state.messages.length)
        state.contextCheckpoint = undefined
        state.contextPressure = undefined
        state.compactionCount = 0
        state.toolGroups = []
        const selectedStore = { ...store, activeThreadId: threadId }
        syncThreadSummaries(state, selectedStore)
        onUpdate(state.messages)
      } else {
        const summary = state.threads.find(item => item.id === threadId)
        if (summary) { summary.title = thread.title || t('ai.newConversationTitle'); summary.messageCount = 0; summary.updatedAt = thread.updatedAt }
      }
      return true
    } catch {
      ElMessage.warning(t('ai.historySaveFailed'))
      return false
    }
  }

  function getSessionState(sessionId: string): AiSessionState {
    return getAiSessionState(sessionId)
  }

  function getQuestionDraft(sessionId: string, run: Pick<AiToolRun, 'id' | 'args'>) {
    return getAiQuestionDraft(getAiSessionState(sessionId), run)
  }

  function saveSessionInput(sessionId: string, input: string) {
    const state = getAiSessionState(sessionId)
    state.input = input
  }

  const api = typeof window === 'undefined' ? undefined : window.LiteConnect
  if (api?.onAiBackgroundReply && !backgroundSubscriptions.has(api)) {
    backgroundSubscriptions.add(api)
    api.onAiBackgroundReply(event => {
      const state = findAiSessionState(event.sessionId)
      if (!state || state.activeThreadId !== event.threadId) return
      const message = fromHistoryRecord(event.record)
      state.toolGroups = normalizeAiToolGroups([...normalizeAiToolGroups(state.toolGroups), ...aiToolGroupsFromHistory([message])])
      message.streaming = event.record.status === 'running'
      const previous = state.messages.find(item => item.id === message.id)
      if (message.streaming) {
        const phase = message.toolRuns?.some(run => run.status === 'question') ? 'question' : message.toolRuns?.some(run => run.status === 'ask') ? 'approval'
          : message.toolRuns?.some(run => run.status === 'running') ? 'tool'
            : message.content ? 'responding' : message.reasoningContent ? 'reasoning' : 'waiting'
        message.activity = { phase, phaseStartedAt: previous?.activity?.phase === phase ? previous.activity.phaseStartedAt : Date.now(), lastActivityAt: Date.now() }
      }
      if (previous) Object.assign(previous, message)
      else state.messages.push(message)
      if (event.passive) {
        const summary = state.threads.find(thread => thread.id === event.threadId)
        if (summary) { summary.messageCount = state.messages.length; summary.updatedAt = Date.now() }
        return
      }
      state.activeRequestId = message.streaming ? event.requestId : null
      if (state.stoppingRequestId !== state.activeRequestId) state.stoppingRequestId = undefined
      setSessionLoading(event.sessionId, !!message.streaming)
      if (!message.streaming) {
        if (state.disposeAfterReply) {
          releaseAiSessionState(event.sessionId)
          syncAiApprovalPending(event.sessionId, false)
          return
        }
        const summary = state.threads.find(thread => thread.id === event.threadId)
        if (summary) { summary.messageCount = state.messages.length; summary.updatedAt = Date.now() }
        void api.getAiSessionStore(event.sessionId).then(store => {
          if (state.activeThreadId !== event.threadId) return
          const thread = store.threads.find(item => item.id === event.threadId)
          state.contextCheckpoint = thread?.contextCheckpoint
          state.compactionCount = Math.max(state.compactionCount, normalizeAiCompactionCount(thread?.compactionCount))
        }).catch(() => {})
        notifyAiReplyComplete(event.sessionId)
      }
    })
  }

  return {
    settings,
    refreshSettings: refreshAiSettings,
    replaceSettings: replaceAiSettings,
    activeProvider,
    displayModelName,
    activeContextWindowTokens,
    createMessage,
    sendText,
    resolveToolApproval,
    answerQuestion,
    getQuestionDraft,
    stopGeneration,
    compactContext,
    clearMessages,
    loadHistory,
    getSessionState,
    saveSessionInput,
    onReplyComplete,
    startNewConversation,
    updateConversation,
    switchConversation,
    deleteConversation,
    changeConversationHistory,
    clearAllConversations,
    regenerateMessage,
    retryMessage,
    editUserMessageAndResend,
    deleteMessage,
  }
}
