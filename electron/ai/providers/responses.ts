import { createHash } from 'node:crypto'
import { AI_MESSAGE_CONTENT_MAX, normalizeAiChatMessage, sanitizeAiToolProtocol } from '../../../shared/aiMessages'
import { validateAiRequestImages } from '../../../shared/aiImages'
import { normalizeResponsesReasoning } from '../../../shared/aiResponsesReasoning'
import { normalizeAiUsage } from '../../../shared/aiUsage'
import { MAX_AI_TOOL_CALLS_PER_ROUND } from '../../../shared/aiToolLimits'
import type { AiChatMessage, AiResolvedConfig } from '../../../shared/types/ai'
import { t } from '../../i18n'
import { AiProviderError, aiProviderStreamError, incompleteAiStream, readAiStream } from './http'
import { getOpenAiEndpointUrl, openaiProvider } from './openai'
import type { AiProviderAdapter } from './types'

function reasoningScope(settings: AiResolvedConfig): string {
  return createHash('sha256').update(JSON.stringify([getOpenAiEndpointUrl(settings.baseUrl, 'responses'), settings.apiKey.trim(), settings.model])).digest('hex')
}

function toResponseInput(settings: AiResolvedConfig, messages: AiChatMessage[], withTools: boolean) {
  const valid = withTools ? sanitizeAiToolProtocol(messages, t) : messages.flatMap(message => normalizeAiChatMessage(message, t) ?? [])
  validateAiRequestImages(valid, t)
  const input: unknown[] = []
  const scope = reasoningScope(settings)
  for (const message of valid) {
    if (message.role === 'tool') {
      if (withTools) input.push({ type: 'function_call_output', call_id: message.toolCallId, output: message.content })
    } else if (message.role === 'assistant') {
      if (withTools && message.responsesReasoning?.scope === scope) input.push(...message.responsesReasoning.items)
      if (message.content.trim()) input.push({ type: 'message', role: 'assistant', content: message.content })
      if (withTools) for (const call of message.toolCalls ?? []) {
        input.push({ type: 'function_call', call_id: call.id, name: call.function.name, arguments: call.function.arguments })
      }
    } else if (message.role === 'user' && message.images?.length) {
      const content: unknown[] = message.content ? [{ type: 'input_text', text: message.content }] : []
      content.push(...message.images.map(image => ({ type: 'input_image', image_url: image.dataUrl, detail: 'auto' })))
      input.push({ role: 'user', content })
    } else input.push({ role: message.role, content: message.content })
  }
  return input
}

function extractUsage(usage: any) {
  if (!usage || typeof usage !== 'object') return undefined
  return normalizeAiUsage({ promptTokens: usage.input_tokens, cachedPromptTokens: usage.input_tokens_details?.cached_tokens,
    completionTokens: usage.output_tokens, reasoningTokens: usage.output_tokens_details?.reasoning_tokens, totalTokens: usage.total_tokens })
}

function responseError(detail: string): never {
  throw new AiProviderError({ kind: 'response', detail })
}

function hasValidArguments(value: unknown): value is string {
  if (typeof value !== 'string' || value.length > AI_MESSAGE_CONTENT_MAX) return false
  try {
    const parsed: unknown = JSON.parse(value)
    return parsed !== null && typeof parsed === 'object' && !Array.isArray(parsed)
  } catch {
    return false
  }
}

function readOutput(settings: AiResolvedConfig, output: any[]): AiChatMessage {
  const message: AiChatMessage = { role: 'assistant', content: '' }
  const reasoning: string[] = []
  const callIds = new Set<string>()
  for (const item of output) {
    if (item?.type === 'message' && Array.isArray(item.content)) {
      for (const part of item.content) {
        if (part?.type === 'output_text' && typeof part.text === 'string') message.content += part.text
        if (part?.type === 'refusal' && typeof part.refusal === 'string') message.content += part.refusal
      }
    } else if (item?.type === 'reasoning' && Array.isArray(item.summary)) {
      for (const part of item.summary) if (part?.type === 'summary_text' && typeof part.text === 'string') reasoning.push(part.text)
    } else if (item?.type === 'function_call') {
      if ((item.status && item.status !== 'completed') || typeof item.call_id !== 'string' || !item.call_id || item.call_id.length > 128
        || typeof item.name !== 'string' || !item.name || item.name.length > 64 || !hasValidArguments(item.arguments)
        || callIds.has(item.call_id) || callIds.size >= MAX_AI_TOOL_CALLS_PER_ROUND) responseError(t('ai.streamIncomplete'))
      callIds.add(item.call_id)
      message.toolCalls ??= []
      message.toolCalls.push({ id: item.call_id, type: 'function', function: { name: item.name, arguments: item.arguments } })
    }
  }
  if (reasoning.length) message.reasoningContent = reasoning.join('\n')
  message.responsesReasoning = normalizeResponsesReasoning({ scope: reasoningScope(settings), items: output.filter(item => item?.type === 'reasoning') })
  return message
}

function finishReason(data: any) {
  if (data?.error || data?.status === 'failed' || data?.status === 'cancelled') {
    throw new AiProviderError({ kind: 'provider', detail: data.error?.message || t('ai.responseIncomplete') })
  }
  if (data?.status === 'incomplete') return data.incomplete_details?.reason === 'max_output_tokens' ? 'length' : 'content_filter'
  return undefined
}

export const responsesProvider: AiProviderAdapter = {
  supportsStreamUsageOption: false,
  allowsCompletionFallback: false,
  buildRequest(settings, messages, options = {}) {
    return {
      url: getOpenAiEndpointUrl(settings.baseUrl, 'responses'),
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${settings.apiKey.trim()}` },
      body: JSON.stringify({
        model: settings.model, input: toResponseInput(settings, messages, Boolean(options.tools)), store: false,
        ...(settings.reasoningEffort ? { reasoning: { effort: settings.reasoningEffort } } : {}),
        ...(options.stream !== undefined ? { stream: options.stream } : {}),
        ...(options.maxTokens !== undefined ? { max_output_tokens: Math.max(16, options.maxTokens) } : {}),
        ...(options.tools ? {
          include: ['reasoning.encrypted_content'], tool_choice: 'auto',
          tools: options.tools.map(tool => ({ type: 'function', ...tool.function, strict: false })),
        } : {}),
      }),
    }
  },
  parseResponse(settings, data) {
    const reason = finishReason(data)
    if (reason) return { content: '', finishReason: reason, usage: extractUsage(data?.usage) }
    const message = readOutput(settings, Array.isArray(data?.output) ? data.output : [])
    return { content: message.content, reasoningContent: message.reasoningContent, usage: extractUsage(data?.usage), apiMessages: [message] }
  },
  async readStream(settings, response, onDelta, signal) {
    let completed = false
    let content = ''
    let reasoning = ''
    const done = new Map<number, any>()
    const startedCalls = new Set<number>()
    let message: AiChatMessage | undefined
    await readAiStream(response, (event, at, markProgress) => {
      if (completed) return
      switch (event?.type) {
        case 'response.output_text.delta':
        case 'response.refusal.delta':
          if (typeof event.delta === 'string' && event.delta) {
            markProgress()
            content += event.delta
            onDelta({ content: event.delta }, at)
          }
          break
        case 'response.reasoning_summary_text.delta':
          if (typeof event.delta === 'string' && event.delta) {
            markProgress()
            reasoning += event.delta
            onDelta({ reasoning: event.delta }, at)
          }
          break
        case 'response.output_item.added':
        case 'response.function_call_arguments.delta':
          if (event.type === 'response.output_item.added' && event.item?.type !== 'function_call') break
          if (!Number.isSafeInteger(event.output_index) || event.output_index < 0) responseError(t('ai.streamIncomplete'))
          startedCalls.add(event.output_index)
          if (event.type === 'response.output_item.added' || event.delta) markProgress()
          onDelta({ toolInput: true }, at)
          break
        case 'response.output_item.done':
          if (Number.isSafeInteger(event.output_index) && event.output_index >= 0) done.set(event.output_index, event.item)
          break
        case 'error':
          throw aiProviderStreamError(event.message || event.error?.message || t('ai.responseIncomplete'), event.code ?? event.error?.code ?? event.error?.type)
        case 'response.failed':
          throw aiProviderStreamError(event.response?.error?.message || t('ai.responseIncomplete'), event.response?.error?.code ?? event.response?.error?.type)
        case 'response.incomplete':
          responseError(t(event.response?.incomplete_details?.reason === 'max_output_tokens' ? 'ai.outputLimitReached' : 'ai.responseIncomplete'))
        case 'response.completed': {
          const reason = finishReason(event.response)
          if (reason) responseError(t(reason === 'length' ? 'ai.outputLimitReached' : 'ai.responseIncomplete'))
          const finalOutput = Array.isArray(event.response?.output) && event.response.output.length ? event.response.output : undefined
          const output = finalOutput || [...done.entries()].sort(([a], [b]) => a - b).map(([, item]) => item)
          for (const index of startedCalls) {
            if ((finalOutput ? finalOutput[index] : done.get(index))?.type !== 'function_call') responseError(t('ai.streamIncomplete'))
          }
          message = readOutput(settings, output)
          if (message.content.startsWith(content)) onDelta({ content: message.content.slice(content.length) }, at)
          else if (content) message.content = content
          if (message.reasoningContent?.startsWith(reasoning)) onDelta({ reasoning: message.reasoningContent.slice(reasoning.length) }, at)
          else if (reasoning) message.reasoningContent = reasoning
          onDelta({ usage: extractUsage(event.response?.usage), toolCalls: message.toolCalls }, at)
          completed = true
          return true
        }
      }
    }, true, signal)
    if (!completed || !message) throw incompleteAiStream()
    return message
  },
  modelsRequest: openaiProvider.modelsRequest,
  parseModelsPage: openaiProvider.parseModelsPage,
}
