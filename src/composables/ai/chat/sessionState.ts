import { reactive, watch } from 'vue'
import type { Session } from '@/domain/session/types'
import { useAiReplyBadge } from '../useAiReplyBadge'
import type { AiSessionState, ChatItem } from '@/domain/ai/chat'
import type { AiThreadSummary } from '@shared/types/ai'
import { syncAiApprovalPending, useAiApprovalHint } from '../useAiApprovalHint'
import { AI_SESSION_OVERHEAD_BYTES, estimateAiTextBytes } from '@shared/appResourceStats'
import { registerAiResourceProbe } from '@/composables/app/rendererResourceRegistry'

// SSH tools still receive the real terminal id. Only renderer state is shared.
type Server = Set<string>
const servers = new Map<string, Server>()
const terminalServers = new Map<string, Server>()
const stateKey = (id: string) => terminalServers.get(id) ?? id
const aiSessionStates = new Map<string | Server, AiSessionState>()

export function aiTerminalIds(id: string): string[] {
  return [...(terminalServers.get(id) ?? [id])]
}

export function syncAiTerminals(sessions: Pick<Session, 'id' | 'connectionId'>[]) {
  const live = new Set(sessions.map(s => s.id))
  for (const { id, connectionId } of sessions) {
    const server = servers.get(connectionId) ?? reactive(new Set<string>())
    servers.set(connectionId, server)
    server.add(id)
    terminalServers.set(id, server)
  }
  for (const [connectionId, server] of servers) {
    for (const id of server) {
      if (live.has(id)) continue
      server.delete(id)
      const next = server.values().next().value
      const badges = useAiReplyBadge()
      if (next && badges.hasUnread(id)) badges.markUnread(next)
      badges.clearUnread(id)
      const pending = useAiApprovalHint().getPendingAction(id)
      if (next && pending) syncAiApprovalPending(next, pending)
      syncAiApprovalPending(id, false)
      if (!next) {
        servers.delete(connectionId)
        disposeAiSessionState(id)
      }
      // Streaming callbacks keep their original terminal id until completion.
      const state = aiSessionStates.get(server)
      const detach = () => {
        if (terminalServers.get(id) === server && !server.has(id)) terminalServers.delete(id)
      }
      if (state?.loading) watch(() => state.loading, detach, { once: true })
      else detach()
    }
  }
}

const contextCompressionNotices = new Map<string, { close: () => void }>()

export function closeContextCompressionNotice(sessionId: string): void {
  contextCompressionNotices.get(sessionId)?.close()
  contextCompressionNotices.delete(sessionId)
}

export function getAiSessionState(sessionId: string): AiSessionState {
  const key = stateKey(sessionId)
  let state = aiSessionStates.get(key)
  if (!state) {
    state = reactive({
      draftImages: [],
      compactionCount: 0,
      messages: reactive([]) as ChatItem[],
      input: '',
      loading: false,
      persisting: false,
      threadChangePending: false,
      activeThreadId: '',
      threads: reactive([]) as AiThreadSummary[],
      activeRequestId: null,
      loaded: false,
      disposeAfterReply: false,
      contextCheckpoint: undefined,
      contextFiles: [],
      defaultContextFiles: [],
    })
    aiSessionStates.set(key, state)
  }
  return state
}

export function listAiResourceUsage(): { sessionCount: number; estimatedBytes: number } {
  let estimatedBytes = 0
  for (const state of aiSessionStates.values()) {
    estimatedBytes += AI_SESSION_OVERHEAD_BYTES
    estimatedBytes += estimateAiTextBytes(state.input?.length || 0)
    estimatedBytes += state.draftImages.reduce((sum, image) => sum + estimateAiTextBytes(image.dataUrl?.length || 0), 0)
    estimatedBytes += estimateAiTextBytes(state.contextFiles.reduce((total, file) => total + file.content.length, 0))
    for (const message of state.messages) {
      estimatedBytes += (message.images || []).reduce((sum, image) => sum + estimateAiTextBytes(image.dataUrl?.length || 0), 0)
      estimatedBytes += estimateAiTextBytes(
        (message.content?.length || 0) + (message.reasoningContent?.length || 0) + (message.backgroundNotice?.length || 0),
      )
    }
  }
  return { sessionCount: aiSessionStates.size, estimatedBytes }
}

/** Release a standalone chat or the last terminal of an SSH connection. */
export function disposeAiSessionState(sessionId: string): void {
  const state = findAiSessionState(sessionId)
  if (!state) return
  syncAiApprovalPending(sessionId, false)
  closeContextCompressionNotice(sessionId)
  state.input = ''
  state.draftImages = []
  state.questionDrafts?.clear()
  if (state.loading) {
    state.disposeAfterReply = true
    if (state.activeRequestId) {
      void window.LiteConnect.aiAbortChatStream(state.activeRequestId).catch(() => { })
    }
    return
  }
  releaseAiSessionState(sessionId)
}

export const findAiSessionState = (id: string) => aiSessionStates.get(stateKey(id))
export const releaseAiSessionState = (id: string) => aiSessionStates.delete(stateKey(id))
export function setContextCompressionNotice(id: string, notice: { close: () => void }) { contextCompressionNotices.set(id, notice) }

registerAiResourceProbe(listAiResourceUsage)
