import { accumulateToolCallDeltas, type AccumulatedToolCall } from './toolCallDeltas'
import { aggregateAiUsage } from '../../../shared/aiUsage'
import type { AiWorkspaceTarget } from '../../../shared/aiWorkspace'
import { MAX_AI_BACKGROUND_CONTINUATIONS, normalizeAiToolRounds } from '../../../shared/aiToolLimits'
import { assertAiImageCapability } from '../../../shared/aiImages'
import { t } from '../../i18n/index'
import { runAiChatCompletion } from './chatCompletion'
import {
  isContextLengthError,
  isOutputLimitError,
  MIN_OUTPUT_RESERVE_TOKENS,
  resolveContextWindowTokens,
} from '../../../shared/aiContext'
import { looksLikeToolsUnsupported } from '../tools/sshToolChat'
import {
  sanitizeAiToolPermission,
  withAiToolPermissionPrompt,
  type AiToolPermissionMode,
} from '../../../shared/aiToolPolicy'
import { appendFinalAssistantTurn, validateAiMessages } from '../../../shared/aiMessages'
import { compactAiLiveMessages, maybeCompactAiContext } from './contextCompaction'
import { aiToolSchemaTokens, measureAiContextPressure, resolveAiContextBudget } from '../../../shared/aiContextPressure'
import { getAiProviderAdapter } from '../providers/registry'
import type { AiProviderRequest } from '../providers/types'
import { createAiStreamControl, clearPendingToolApprovals, clearPendingUserQuestions } from '../tools/streamControl'
import { executeAiToolCall } from '../tools/toolExecution'
import type { AiToolApprovalObserver } from '../tools/toolExecutionContext'
import type {
  AiChatMessage,
  AiChatStreamPayload,
  AiContextCheckpoint,
  AiHistoryRecord,
  AiResolvedConfig,
  AiToolRun,
  AiUsage,
  AiContextPressure,
} from '../../../shared/types/ai'
import type { SshMcpRuntime } from '../../mcp/runtime'
import type { McpTransferContext } from '../../mcp/ports'
import { AiProviderError, createAiRequestWithRetries, readHttpErrorMessage } from '../providers/http'
import { buildAiRequestEnvironment, packRequestMessages } from './requestContext'
import { AI_QUESTION_TOOL } from '../../../shared/aiQuestions'
import { AI_LOAD_TOOLS, aiToolGroupsFromHistory, normalizeAiToolGroups, type AiToolGroup } from '../../../shared/aiToolCatalog'
import { sshToolsForChat } from '../../../shared/aiSidebarPrompt'
import { workspaceToolsForChat } from '../../../shared/aiWorkspacePrompt'
import type { AiKnowledgeAccess } from '../../../shared/aiKnowledge'

export async function runAiChatStream(opts: {
  emit: (payload: AiChatStreamPayload) => void
  checkpoint?: () => Promise<void>
  abortController?: AbortController
  requestId: string
  messages: unknown
  sessionId?: string
  workspaceTargets?: AiWorkspaceTarget[]
  transferContext?: McpTransferContext
  cwd?: string
  settings: AiResolvedConfig
  sshMcpRuntime?: SshMcpRuntime
  knowledge?: AiKnowledgeAccess
  onBackgroundJobsStarted?: (jobIds: string[]) => void
  onBackgroundJobCollected?: (jobId: string) => void
  scheduleBackgroundJob?: Parameters<typeof executeAiToolCall>[1]['scheduleBackgroundJob']
  pendingBackgroundResults?: () => { notice: string; acknowledge: () => void } | undefined
  persistBackgroundResults?: (notice: string, apiMessages: AiChatMessage[]) => Promise<void>
  foregroundOnly?: boolean
  allowQuestions?: boolean
  toolGroups?: readonly AiToolGroup[]
  getToolPermission?: () => AiToolPermissionMode
  onToolApprovalRequested?: AiToolApprovalObserver
  contextHistory?: {
    /** New application events not yet part of completed display history. */
    continuation?: AiChatMessage[]
    compactionCount?: number
    records: AiHistoryRecord[]
    checkpoint?: AiContextCheckpoint
    saveCheckpoint: (checkpoint: AiContextCheckpoint) => Promise<void>
  }
}): Promise<{
  content: string
  reasoningContent?: string
  usage?: AiUsage
  toolRuns?: AiToolRun[]
  aborted?: boolean
  apiMessages?: AiChatMessage[]
  contextCheckpoint?: AiContextCheckpoint
  contextPressure?: AiContextPressure
}> {
  const { requestId, messages, sessionId, cwd, settings, sshMcpRuntime, getToolPermission } = opts
  const currentToolPermission = () =>
    sanitizeAiToolPermission(getToolPermission?.() ?? settings.toolPermission)
  if (!requestId || typeof requestId !== 'string') {
    throw new Error('Invalid AI request id')
  }
  const provider = getAiProviderAdapter(settings.protocol)
  const chatMessages = validateAiMessages(messages, t)
  assertAiImageCapability(chatMessages, settings.supportsImages, t)

  let receivedText = false
  let receivedToolCall = false
  const send = (payload: AiChatStreamPayload) => {
    if (payload.type === 'content' || payload.type === 'reasoning') receivedText = true
    opts.emit(payload)
  }

  const workspaceTargets = opts.workspaceTargets
  const allowQuestions = opts.allowQuestions !== false && !opts.foregroundOnly
  let toolGroups = normalizeAiToolGroups([...normalizeAiToolGroups(opts.toolGroups), ...aiToolGroupsFromHistory(opts.contextHistory?.records || [])])
  const environment = await buildAiRequestEnvironment({ sessionId, cwd, workspaceTargets, sshMcpRuntime, allowQuestions, toolGroups, knowledge: opts.knowledge })
  const { boundSessionId, useTools } = environment
  const requestSystem = () => useTools ? withAiToolPermissionPrompt(environment.extraSystem, currentToolPermission(), t) : environment.extraSystem
  let tools = environment.tools
  const loadTools = (groups: AiToolGroup[]) => {
    toolGroups = normalizeAiToolGroups([...toolGroups, ...groups])
    tools = [...(workspaceTargets ? workspaceToolsForChat(toolGroups) : sshToolsForChat(toolGroups)), ...environment.localTools]
      .filter(tool => allowQuestions || tool.function.name !== AI_QUESTION_TOOL)
    return { loadedGroups: toolGroups, tools: tools.map(tool => tool.function.name) }
  }

  const control = opts.abortController ? undefined : createAiStreamControl(requestId)
  const abortController = opts.abortController || control!.controller
  const cleanupStream = () => control?.cleanup()
  const usageRequests: (AiUsage | undefined)[] = []
  const reportUsage = () => {
    const usage = aggregateAiUsage(usageRequests)
    if (usage) send({ type: 'usage', value: usage })
    return usage
  }
  let contextMessages = chatMessages
  let activeContextCheckpoint = opts.contextHistory?.checkpoint
  if (opts.contextHistory) {
    try {
      const prepared = await maybeCompactAiContext({
        compactionCount: opts.contextHistory.compactionCount,
        records: opts.contextHistory.records,
        continuation: opts.contextHistory.continuation,
        checkpoint: opts.contextHistory.checkpoint,
        settings,
        extraSystem: requestSystem(),
        tools,
        signal: abortController.signal,
        emit: send,
        saveCheckpoint: opts.contextHistory.saveCheckpoint,
        onUsage: usage => { usageRequests.push(usage); reportUsage() },
      })
      contextMessages = prepared.messages
      activeContextCheckpoint = prepared.checkpoint
    } catch (error) {
      cleanupStream()
      throw error
    }
  }
  const packMessages = (incoming: AiChatMessage[], budgetTokens?: number) => packRequestMessages(settings, incoming, budgetTokens, requestSystem(), undefined, aiToolSchemaTokens(tools))
  let packedMessages: AiChatMessage[]
  try { packedMessages = packMessages(contextMessages) } catch (error) { cleanupStream(); throw error }

  // A provider may cap output lower than the model advertises; a retry lowers this value.
  let outputCap = resolveAiContextBudget(settings).outputReserveTokens
  let streamAccepted = false
  let roundRetries: ReturnType<typeof createAiRequestWithRetries> | undefined
  const receivedBackgroundMessages: AiChatMessage[] = []
  try {
    let apiMessages: AiChatMessage[] = packedMessages
    const contentParts: string[] = []
    let reasoningContent = ''
    let lastRoundMessage: AiChatMessage = { role: 'assistant', content: '' }
    const toolRuns: AiToolRun[] = []
    let toolsEnabled = Boolean(useTools && tools)
    let overflowRecovered = false
    const generatedMessages: AiChatMessage[] = []
    let contextPressure: AiContextPressure | undefined
    const reportPressure = (messages: AiChatMessage[]) => {
      contextPressure = measureAiContextPressure({ ...settings, extraSystem: requestSystem(), toolSchemaTokens: aiToolSchemaTokens(toolsEnabled ? tools : undefined), messages })
      send({ type: 'context-pressure', value: contextPressure })
      return contextPressure
    }
    const compactStep = (messages: AiChatMessage[], force = false) => compactAiLiveMessages({
      settings, extraSystem: requestSystem(), tools: toolsEnabled ? tools : undefined, messages, force,
      signal: abortController.signal, emit: send, onUsage: usage => { usageRequests.push(usage); reportUsage() },
    })

    const turnApiMessages = (): AiChatMessage[] | undefined => {
      const generated = appendFinalAssistantTurn(
        generatedMessages,
        lastRoundMessage,
      )
      return generated.length ? generated : undefined
    }

    const receiveBackgroundResults = async (appendRound = false) => {
      if (abortController.signal.aborted) return false
      const pending = opts.pendingBackgroundResults?.()
      if (!pending) return false
      if (appendRound) {
        const intermediate = appendFinalAssistantTurn([], lastRoundMessage)
        apiMessages.push(...intermediate)
        generatedMessages.push(...intermediate)
        lastRoundMessage = { role: 'assistant', content: '' }
      }
      const message: AiChatMessage = { role: 'user', content: pending.notice }
      apiMessages.push(message)
      generatedMessages.push(message)
      receivedBackgroundMessages.push(message)
      // Persist the original transcript, not its potentially compacted API projection.
      await opts.persistBackgroundResults?.(pending.notice, generatedMessages)
      pending.acknowledge()
      return true
    }

    const maxToolRounds = normalizeAiToolRounds(settings.maxToolRounds)
    let toolRounds = 0
    let continuations = 0
    let receivedAtEnd = false
    for (let round = 0; round < maxToolRounds + MAX_AI_BACKGROUND_CONTINUATIONS; round++) {
      if (abortController.signal.aborted) break
      if (!receivedAtEnd) await receiveBackgroundResults()
      receivedAtEnd = false
      if (abortController.signal.aborted) break
      if (round > 0) apiMessages = packMessages(await compactStep(apiMessages))
      else apiMessages = packMessages(apiMessages)
      reportPressure(apiMessages)

      roundRetries = createAiRequestWithRetries(send)
      const { fetchRequest, waitForStreamRetry } = roundRetries
      const sendRequest = (request: AiProviderRequest) => fetchRequest(request.url, {
        method: 'POST', headers: request.headers, body: request.body, signal: abortController.signal,
      })
      const openStream = async (msgs: AiChatMessage[], withTools: boolean) => {
        const buildRequest = (includeUsage: boolean) => provider.buildRequest(settings, msgs, {
          stream: true, includeUsage, tools: withTools ? tools : undefined, maxTokens: outputCap,
        })
        send({ type: 'model-status', value: 'requesting' })
        let request = buildRequest(true)
        let response = await sendRequest(request)
        if (provider.supportsStreamUsageOption && !response.ok && (response.status === 400 || response.status === 422)) {
          const detail = await readHttpErrorMessage(response.clone(), '')
          if (/stream[_\s-]?options|include[_\s-]?usage/i.test(detail)) {
            request = buildRequest(false)
            response = await sendRequest(request)
          }
        }
        return { response, request }
      }

      streamAccepted = false
      let opened = await openStream(apiMessages, toolsEnabled)
      let failure = ''
      // Every branch is guarded, so the loop only walks the recovery steps that apply.
      for (let attempt = 0; !opened.response.ok && attempt < 8; attempt++) {
        const { response } = opened
        failure = await readHttpErrorMessage(response, `AI request failed (${response.status})`)
        if (toolsEnabled && !receivedToolCall && looksLikeToolsUnsupported(failure)) {
          toolsEnabled = false
          opened = await openStream(apiMessages, false)
          continue
        }
        if (isContextLengthError(failure) && !overflowRecovered) {
          overflowRecovered = true
          const before = reportPressure(apiMessages).usedTokens
          const recovered = await compactStep(apiMessages, true)
          const smaller = measureAiContextPressure({ ...settings, extraSystem: requestSystem(), toolSchemaTokens: aiToolSchemaTokens(toolsEnabled ? tools : undefined), messages: recovered }).usedTokens < before
          apiMessages = packMessages(recovered, smaller ? undefined : Math.max(4_096, Math.floor(resolveContextWindowTokens(settings.model, settings.contextWindowTokens) / 2)))
          reportPressure(apiMessages)
          opened = await openStream(apiMessages, toolsEnabled)
          continue
        }
        if (isOutputLimitError(failure) && outputCap > MIN_OUTPUT_RESERVE_TOKENS) {
          const reduced = Math.max(MIN_OUTPUT_RESERVE_TOKENS, Math.floor(outputCap / 2))
          if (reduced < outputCap) {
            outputCap = reduced
            opened = await openStream(apiMessages, toolsEnabled)
            continue
          }
        }
        break
      }
      let { response } = opened
      let completedRound
      // Discard a failed attempt before replaying the accepted request. Tool dispatch stays outside this loop.
      for (;;) {
        if (!response.ok) {
          const status = response.status
          throw new AiProviderError({ kind: 'http', status, detail: await readHttpErrorMessage(response, failure || `AI request failed (${status})`) })
        }
        streamAccepted = true
        const usageIndex = usageRequests.push(undefined) - 1
        reportUsage()
        send({ type: 'model-status', value: 'waiting' })

        let roundContent = ''
        let roundReasoning = ''
        let firstOutputAt: number | undefined
        let lastOutputAt = 0
        const toolAcc = new Map<number, AccumulatedToolCall>()
        let roundMessage: AiChatMessage
        try {
          roundMessage = await provider.readStream(settings, response, (delta, receivedAt) => {
            if (abortController.signal.aborted) return
            const contentDelta = delta.content
            const reasoningDelta = delta.reasoning
            const chunkUsage = delta.usage
            if (contentDelta || reasoningDelta || delta.toolInput || delta.toolCalls?.length) {
              firstOutputAt ??= receivedAt
              lastOutputAt = receivedAt
            }
            accumulateToolCallDeltas(toolAcc, delta.toolCalls)
            if (delta.toolInput || delta.toolCalls?.length) {
              receivedToolCall = true
              send({ type: 'model-status', value: 'tool-input' })
            }
            if (reasoningDelta) {
              roundReasoning += reasoningDelta
              send({ type: 'reasoning', value: reasoningDelta })
            }
            if (contentDelta) {
              roundContent += contentDelta
              send({ type: 'content', value: contentDelta })
            }
            if (chunkUsage) {
              usageRequests[usageIndex] = chunkUsage
              reportUsage()
            }
          }, abortController.signal)
        } catch (error) {
          if (!await waitForStreamRetry(error, abortController.signal, { content: roundContent.length, reasoning: roundReasoning.length })) throw error
          streamAccepted = false
          failure = ''
          response = await sendRequest(opened.request)
          continue
        }

        const roundUsage = usageRequests[usageIndex]
        const durationMs = Math.round(lastOutputAt - (firstOutputAt ?? lastOutputAt))
        if (!abortController.signal.aborted && roundUsage?.completionTokens && durationMs > 0) {
          usageRequests[usageIndex] = { ...roundUsage, streamOutput: { tokens: roundUsage.completionTokens, durationMs } }
          reportUsage()
        }
        completedRound = { roundMessage, roundContent, roundReasoning, calls: [...toolAcc.values()].filter(c => c.name) }
        break
      }

      const { roundMessage, roundContent, roundReasoning, calls } = completedRound
      lastRoundMessage = roundMessage
      reasoningContent += roundReasoning
      if (roundContent.trim()) contentParts.push(roundContent)

      if (!abortController.signal.aborted && (!calls.length || !toolsEnabled) && !roundContent.trim()) {
        throw new Error(t('ai.noMessageContent'))
      }
      if (abortController.signal.aborted) break
      if (!calls.length || !toolsEnabled || !sshMcpRuntime) {
        if (continuations < MAX_AI_BACKGROUND_CONTINUATIONS && await receiveBackgroundResults(true)) {
          continuations++
          receivedAtEnd = true
          if (roundContent.trim()) send({ type: 'content', value: '\n\n' })
          continue
        }
        break
      }

      const assistantToolCalls = calls.map((c, i) => ({
        id: c.id || `call_${round}_${i}`,
        type: 'function' as const,
        function: { name: c.name, arguments: c.arguments || '{}' },
      }))
      const assistantExchange: AiChatMessage = {
        ...roundMessage,
        role: 'assistant',
        content: roundContent || '',
        ...(roundReasoning ? { reasoningContent: roundReasoning } : {}),
        toolCalls: assistantToolCalls,
      }
      apiMessages.push(assistantExchange)
      generatedMessages.push(assistantExchange)

      const questionCall = allowQuestions ? assistantToolCalls.find(call => call.function.name === AI_QUESTION_TOOL) : undefined
      const loadingCall = assistantToolCalls.find(call => call.function.name === AI_LOAD_TOOLS)
      // A batch is planned against this request's catalog. Newly loaded schemas
      // may be used only after the model has received and read the load result.
      const availableTools = new Set(tools?.map(tool => tool.function.name))
      for (const call of assistantToolCalls) {
        if (abortController.signal.aborted) break
        // A preplanned command cannot depend on an answer the model has not read.
        // Complete the declared protocol with a non-execution result instead.
        if ((questionCall && call !== questionCall) || (!questionCall && loadingCall && call !== loadingCall)) {
          const content = questionCall
            ? 'QUESTION_BATCH_DEFERRED: This tool was not executed. Interpret the user answer or cancellation from ask_user before planning further tool calls. Call ask_user alone.'
            : 'TOOL_LOAD_BATCH_DEFERRED: This tool was not executed. Read the load_tools result and the loaded schemas before planning further tool calls. Call load_tools alone.'
          const run: AiToolRun = { id: call.id, name: call.function.name, args: call.function.arguments, content, isError: true, status: 'done' }
          send({ type: 'tool', value: { ...run, phase: 'done' } })
          toolRuns.push(run)
          const message: AiChatMessage = { role: 'tool', toolCallId: call.id, content }
          apiMessages.push(message)
          generatedMessages.push(message)
          await opts.checkpoint?.()
          continue
        }
        const result = await executeAiToolCall(call, {
          requestId, boundSessionId, workspaceTargets, sshMcpRuntime,
          knowledge: opts.knowledge,
          signal: abortController.signal, send, getToolPermission: currentToolPermission,
          transferContext: opts.transferContext,
          checkpoint: opts.checkpoint, foregroundOnly: opts.foregroundOnly,
          allowQuestions,
          availableTools, loadTools,
          onToolApprovalRequested: opts.onToolApprovalRequested,
          onBackgroundJobsStarted: opts.onBackgroundJobsStarted,
          onBackgroundJobCollected: opts.onBackgroundJobCollected,
          scheduleBackgroundJob: opts.scheduleBackgroundJob,
        })
        if (!result) break
        toolRuns.push(result.run)
        apiMessages.push(result.message)
        generatedMessages.push(result.message)
        await opts.checkpoint?.()
      }
      toolRounds++
      if (toolRounds === maxToolRounds && !abortController.signal.aborted) {
        const notice = t('ai.toolRoundLimitReached', { count: maxToolRounds })
        contentParts.push(notice)
        lastRoundMessage = { role: 'assistant', content: notice }
        send({ type: 'content', value: `\n\n${notice}` })
        await opts.checkpoint?.()
        break
      }
    }

    const content = contentParts.join('\n\n')
    const apiTurn = turnApiMessages()
    reportPressure(appendFinalAssistantTurn(apiMessages, lastRoundMessage))
    if (abortController.signal.aborted) {
      send({ type: 'done' })
      return {
        content,
        reasoningContent: reasoningContent || undefined,
        usage: aggregateAiUsage(usageRequests),
        toolRuns,
        aborted: true,
        apiMessages: apiTurn,
        contextCheckpoint: activeContextCheckpoint,
        contextPressure,
      }
    }

    send({ type: 'done' })
    return {
      content,
      reasoningContent: reasoningContent || undefined,
      usage: aggregateAiUsage(usageRequests),
      toolRuns,
      apiMessages: apiTurn,
      contextCheckpoint: activeContextCheckpoint,
      contextPressure,
    }
  } catch (err: any) {
    if (abortController.signal.aborted || err?.name === 'AbortError') {
      send({ type: 'done' })
      return { content: '', aborted: true, contextCheckpoint: activeContextCheckpoint }
    }
    if (!receivedText && !receivedToolCall && streamAccepted && provider.allowsCompletionFallback && roundRetries) {
      const signal = abortController.signal
      const retry = roundRetries
      let reply
      try {
        if (!await retry.waitForFallback(signal)) throw err
        reply = await runAiChatCompletion(
          settings, [...contextMessages, ...receivedBackgroundMessages], signal, requestSystem(), undefined, retry.fetchRequest,
        )
      } catch (error) {
        if (!signal.aborted) throw error
        send({ type: 'done' })
        return { content: '', aborted: true, contextCheckpoint: activeContextCheckpoint }
      }
      if (reply.reasoningContent) send({ type: 'reasoning', value: reply.reasoningContent })
      send({ type: 'content', value: reply.content })
      usageRequests.push(reply.usage)
      const usage = reportUsage()
      send({ type: 'done' })
      return {
        ...reply,
        usage,
        apiMessages: [...receivedBackgroundMessages, ...(reply.apiMessages || [{ role: 'assistant', content: reply.content, reasoningContent: reply.reasoningContent }])],
        contextCheckpoint: activeContextCheckpoint,
      }
    }
    throw err
  } finally {
    clearPendingToolApprovals(requestId)
    clearPendingUserQuestions(requestId)
    cleanupStream()
  }
}
