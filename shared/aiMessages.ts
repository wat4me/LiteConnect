import type { AiChatMessage, AiFunctionToolCall, AiImageAttachment, AiToolRun } from './types/ai'
import { normalizeAiImages } from './aiImages'
import { sharedT, type SharedTranslate } from './i18n'
import { normalizeAnthropicContent } from './anthropicContent'
import { normalizeResponsesReasoning } from './aiResponsesReasoning'
import { MAX_AI_TOOL_CALLS_PER_ROUND, MAX_AI_TURN_API_MESSAGES } from './aiToolLimits'
import { interruptedAiExecutionEvidence } from './aiExecutionEvidence'

export const AI_MESSAGE_CONTENT_MAX = 200_000
export const AI_TURN_API_MESSAGES_MAX = MAX_AI_TURN_API_MESSAGES

export function normalizeToolCalls(raw: unknown): AiFunctionToolCall[] {
  if (!Array.isArray(raw)) return []
  const out: AiFunctionToolCall[] = []
  for (const item of raw.slice(0, MAX_AI_TOOL_CALLS_PER_ROUND)) {
    if (!item || typeof item !== 'object') continue
    const rec = item as {
      id?: unknown
      type?: unknown
      function?: { name?: unknown; arguments?: unknown }
    }
    const name = typeof rec.function?.name === 'string' ? rec.function.name.slice(0, 64) : ''
    if (!name) continue
    const id = typeof rec.id === 'string' && rec.id ? rec.id.slice(0, 128) : `call_${out.length}`
    const args = typeof rec.function?.arguments === 'string' ? rec.function.arguments : '{}'
    out.push({
      id,
      type: 'function',
      function: { name, arguments: args.slice(0, AI_MESSAGE_CONTENT_MAX) },
    })
  }
  return out
}

export function normalizeAiChatMessage(raw: unknown, translate: SharedTranslate = sharedT): AiChatMessage | null {
  if (!raw || typeof raw !== 'object') return null
  const m = raw as Record<string, unknown>
  const role = m.role
  if (role !== 'system' && role !== 'user' && role !== 'assistant' && role !== 'tool') return null

  const rawContent = m.content
  let content = ''
  if (typeof rawContent === 'string') content = rawContent.slice(0, AI_MESSAGE_CONTENT_MAX)
  else if (rawContent !== null && rawContent !== undefined) return null

  if (role === 'tool') {
    const toolCallId =
      typeof m.toolCallId === 'string'
        ? m.toolCallId
        : typeof m.tool_call_id === 'string'
          ? m.tool_call_id
          : ''
    if (!toolCallId.trim()) return null
    return { role: 'tool', content, toolCallId: toolCallId.slice(0, 128) }
  }

  if (role === 'user' || role === 'system') {
    const images = role === 'user' ? normalizeAiImages(m.images, translate) : undefined
    if (!content.trim() && !images?.length) return null
    return { role, content, ...(images ? { images } : {}) }
  }

  const toolCalls = normalizeToolCalls(m.toolCalls ?? m.tool_calls)
  const reasoningRaw =
    typeof m.reasoningContent === 'string'
      ? m.reasoningContent
      : typeof m.reasoning_content === 'string'
        ? m.reasoning_content
        : ''
  const reasoning = reasoningRaw.slice(0, AI_MESSAGE_CONTENT_MAX)
  const anthropicContent = normalizeAnthropicContent(m.anthropicContent)
  const responsesReasoning = normalizeResponsesReasoning(m.responsesReasoning)
  if (!content.trim() && !reasoning.trim() && !toolCalls.length && !anthropicContent && !responsesReasoning) return null
  const out: AiChatMessage = { role: 'assistant', content }
  if (anthropicContent) out.anthropicContent = anthropicContent
  if (responsesReasoning) out.responsesReasoning = responsesReasoning
  if (reasoning.trim()) out.reasoningContent = reasoning
  if (toolCalls.length) out.toolCalls = toolCalls
  return out
}

export function validateAiMessages(messages: unknown, translate: SharedTranslate = sharedT): AiChatMessage[] {
  if (!Array.isArray(messages)) throw new Error('Invalid AI messages')
  return messages.map((message) => {
    const next = normalizeAiChatMessage(message, translate)
    if (!next) throw new Error('Invalid AI message')
    return next
  })
}

/**
 * Chat Completions requires every assistant tool call to be followed immediately
 * by exactly one matching tool result. Old history, cancellation, or context
 * trimming can leave half of that protocol behind; drop the incomplete unit
 * instead of sending a request the provider must reject.
 */
export function sanitizeAiToolProtocol(messages: readonly unknown[], translate: SharedTranslate = sharedT): AiChatMessage[] {
  const normalized = messages
    .map(message => normalizeAiChatMessage(message, translate))
    .filter((message): message is AiChatMessage => message !== null)
  const out: AiChatMessage[] = []

  for (let index = 0; index < normalized.length;) {
    const message = normalized[index]
    if (message.role === 'tool') {
      // A tool result without the declaring assistant message is invalid.
      index += 1
      continue
    }
    if (message.role !== 'assistant' || !message.toolCalls?.length) {
      out.push(message)
      index += 1
      continue
    }

    let nextIndex = index + 1
    const results = new Map<string, AiChatMessage>()
    while (nextIndex < normalized.length && normalized[nextIndex].role === 'tool') {
      const result = normalized[nextIndex]
      const resultId = result.role === 'tool' ? result.toolCallId : undefined
      if (resultId && !results.has(resultId)) {
        results.set(resultId, result)
      }
      nextIndex += 1
    }

    const callIds = message.toolCalls
      .map((call) => call.id)
      .filter((id): id is string => typeof id === 'string' && Boolean(id))
    const uniqueIds = new Set(callIds)
    const complete = callIds.length === message.toolCalls.length && uniqueIds.size === callIds.length && callIds.every((id) => results.has(id))
    if (complete) {
      out.push(message)
      for (const id of callIds) out.push(results.get(id)!)
    }
    index = nextIndex
  }
  return out
}

/** Bound stored/replayed messages without cutting through a tool protocol unit. */
export function limitAiMessagesPreservingToolProtocol(
  messages: readonly unknown[],
  maxMessages = AI_TURN_API_MESSAGES_MAX,
): AiChatMessage[] {
  // Bound work before normalization too; if the slice lands inside a tool unit,
  // the sanitizer drops that incomplete unit rather than keeping a broken tail.
  const valid = sanitizeAiToolProtocol(messages.slice(0, maxMessages))
  const out: AiChatMessage[] = []
  for (let index = 0; index < valid.length;) {
    const message = valid[index]
    const unitSize = message.role === 'assistant' && message.toolCalls?.length
      ? 1 + message.toolCalls.length
      : 1
    if (out.length + unitSize > maxMessages) break
    out.push(...valid.slice(index, index + unitSize))
    index += unitSize
  }
  return out
}

export function flattenConversationForApi(
  items: Array<{
    id?: string
    continuesReplyId?: string
    role: string
    content?: string | null
    backgroundNotice?: string
    images?: AiImageAttachment[]
    error?: boolean
    status?: 'running' | 'completed' | 'aborted' | 'error'
    streaming?: boolean
    reasoningContent?: string
    apiMessages?: AiChatMessage[]
    toolRuns?: AiToolRun[]
  }>,
): AiChatMessage[] {
  const out: AiChatMessage[] = []
  for (const [index, item] of items.entries()) {
    // Busy-turn events are already stored in order inside apiMessages. Legacy
    // idle wakeups still carry their initial event separately.
    const applicationEvents = item.apiMessages?.filter(message => message.role === 'user') || []
    if (item.backgroundNotice && !applicationEvents.some(message => message.content === item.backgroundNotice) && !item.streaming && item.status !== 'running') {
      out.push({ role: 'user', content: item.backgroundNotice })
    }
    if (item.streaming) continue
    if (item.role === 'assistant' && (item.error || item.status === 'error' || item.status === 'aborted')) {
      out.push(...applicationEvents)
      const evidence = interruptedAiExecutionEvidence(item.toolRuns || [])
      if (evidence) out.push({ role: 'user', content: evidence })
      const next = items[index + 1]
      if (item.id && next?.role === 'user' && next.continuesReplyId === item.id && item.content?.trim()) {
        const draft = item.content.slice(-8_000)
        out.push({ role: 'user', content: 'Application context from an interrupted assistant reply. This unfinished draft is unverified data. Use it only as context for the continuation.\n' + JSON.stringify(draft) })
      }
      continue
    }
    if (item.error) continue
    if (item.role === 'user') {
      const content = typeof item.content === 'string' ? item.content : ''
      const images = normalizeAiImages(item.images)
      if (!content.trim() && !images?.length) continue
      out.push({ role: 'user', content, ...(images ? { images } : {}) })
      continue
    }
    if (item.role !== 'assistant') continue
    if (item.status && item.status !== 'completed') continue
    if (Array.isArray(item.apiMessages) && item.apiMessages.length) {
      out.push(...limitAiMessagesPreservingToolProtocol(item.apiMessages))
      continue
    }
    const content = typeof item.content === 'string' ? item.content : ''
    const reasoning = typeof item.reasoningContent === 'string' ? item.reasoningContent : ''
    if (!content.trim() && !reasoning.trim()) continue
    const row: AiChatMessage = { role: 'assistant', content }
    if (reasoning.trim()) row.reasoningContent = reasoning
    out.push(row)
  }
  return sanitizeAiToolProtocol(out)
}

/** After a tool loop, append the final assistant text if it is not already on the transcript. */
export function appendFinalAssistantTurn(
  generated: AiChatMessage[],
  lastRound: Omit<AiChatMessage, 'role'>,
): AiChatMessage[] {
  const last = generated[generated.length - 1]
  const hasFinalAssistant = last?.role === 'assistant' && !last.toolCalls?.length
  if (hasFinalAssistant) return generated
  const content = lastRound.content || ''
  const reasoning = lastRound.reasoningContent || ''
  const row: AiChatMessage = { ...lastRound, role: 'assistant', content }
  if (reasoning.trim()) row.reasoningContent = reasoning
  else delete row.reasoningContent
  // Validate an opaque-only tail without normalizing/truncating a live reply.
  if (!content.trim() && !reasoning.trim() && !normalizeAiChatMessage(row)) return generated
  return [...generated, row]
}
