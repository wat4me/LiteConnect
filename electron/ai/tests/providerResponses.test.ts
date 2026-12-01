import { afterEach, expect, it, vi } from 'vitest'
import type { AiChatMessage, AiResolvedConfig } from '../../../shared/types/ai'
import type { SshMcpRuntime } from '../../mcp/runtime'
import { runAiChatStream } from '../execution/chatStream'
import { runPersistedAiReply } from '../execution/streamPersistence'
import { getAiChatCompletionsUrl, getAiModelsUrl } from '../providers/openai'
import { responsesProvider } from '../providers/responses'

const settings: AiResolvedConfig = {
  protocol: 'openai-responses', baseUrl: 'https://example.test/gateway/v1/chat/completions',
  apiKey: 'fixture-key', model: 'fixture-model', systemPrompt: '', temperature: 0.7, toolPermission: 'readonly',
}
const reasoning = {
  type: 'reasoning', id: 'rs_fixture', encrypted_content: 'opaque',
  summary: [{ type: 'summary_text', text: 'Check the host.' }],
}
const call = {
  type: 'function_call', id: 'fc_fixture', call_id: 'call_fixture', status: 'completed',
  name: 'exec', arguments: '{"command":"hostname","risk":"read","explanation":"Check host name"}',
}
const usage = { input_tokens: 100, input_tokens_details: { cached_tokens: 60 }, output_tokens: 15, output_tokens_details: { reasoning_tokens: 5 }, total_tokens: 115 }
const message = {
  type: 'message', id: 'msg_fixture', role: 'assistant', status: 'completed',
  content: [{ type: 'output_text', text: '完成。', annotations: [] }],
}
const user: AiChatMessage = { role: 'user', content: 'Check the host.' }
const sessionId = 'ea6f5590-2dfc-404e-8af6-fc65dd9c28c7'

function sse(events: unknown[], tail = '') {
  return new Response(events.map(event => `data: ${JSON.stringify(event)}\r\n\r\n`).join('') + tail, { headers: { 'Content-Type': 'text/event-stream' } })
}

const callEvents = [
  { type: 'response.output_item.added', output_index: 1, item: { ...call, status: 'in_progress', arguments: '' } },
  { type: 'response.function_call_arguments.delta', output_index: 1, delta: call.arguments.slice(0, 10) },
  { type: 'response.output_item.done', output_index: 1, item: call },
]

afterEach(() => vi.unstubAllGlobals())

it('maps the selected endpoint, images, tools and controls to the Responses wire format', () => {
  const image = { id: 'a'.repeat(64), name: 'pixel.png', mimeType: 'image/png' as const, width: 1, height: 1, dataUrl: 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/XioAAAAASUVORK5CYII=' }
  const request = responsesProvider.buildRequest(settings, [{ ...user, images: [image] }], {
    stream: true, maxTokens: 2048, tools: [{ type: 'function', function: { name: 'exec', parameters: { type: 'object' } } }],
  })
  expect(request.url).toBe('https://example.test/gateway/v1/responses')
  expect(getAiChatCompletionsUrl(request.url)).toBe(settings.baseUrl)
  expect(getAiModelsUrl(request.url)).toBe('https://example.test/gateway/v1/models')
  expect(JSON.parse(request.body)).toEqual({
    model: settings.model, stream: true, store: false, max_output_tokens: 2048,
    input: [{ role: 'user', content: [{ type: 'input_text', text: user.content }, { type: 'input_image', image_url: image.dataUrl, detail: 'auto' }] }],
    tools: [{ type: 'function', name: 'exec', parameters: { type: 'object' }, strict: false }],
    tool_choice: 'auto', include: ['reasoning.encrypted_content'],
  })
})

it.each(['eof', 'provider error'])('shares the retry budget for a 503 and a mid-stream %s after a completed tool call', async ending => {
  const partialText = 'discarded draft 🚧'
  const partialReasoning = 'discarded reasoning'
  const interruption = [
    { type: 'response.output_text.delta', delta: partialText },
    { type: 'response.reasoning_summary_text.delta', delta: partialReasoning },
    ...callEvents,
  ]
  const broken = ending === 'eof' ? sse(interruption, 'data: {"type":') : sse([
    ...interruption, { type: 'response.failed', response: { error: { code: 'server_error', message: 'upstream failed' } } },
  ])
  const fetcher = vi.fn().mockResolvedValueOnce(sse([
    { type: 'response.reasoning_summary_text.delta', delta: 'Check the host.' },
    ...callEvents,
    { type: 'response.completed', response: { status: 'completed', output: [reasoning, call], usage } },
  ])).mockResolvedValueOnce(Response.json({ error: { message: 'upstream first event timeout' } }, { status: 503, headers: { 'retry-after-ms': '0' } }))
    .mockResolvedValueOnce(broken)
    .mockResolvedValueOnce(sse([
    { type: 'response.output_text.delta', delta: '完成' },
    { type: 'response.completed', response: { status: 'completed', output: [message], usage } },
  ]))
  vi.stubGlobal('fetch', fetcher)
  const runtimeCall = vi.fn(async (_name: string) => ({ isError: false, content: 'fixture-host' }))
  const emit = vi.fn()
  const save = vi.fn()
  const result = await runPersistedAiReply({
    target: { sessionId, threadId: 'fixture-thread', assistantMessageId: 'fixture-reply', createdAt: 1 },
    save, publish: emit,
    run: (emit, checkpoint) => runAiChatStream({
      settings, sessionId, requestId: 'responses-reply', messages: [user],
      emit, checkpoint, sshMcpRuntime: { call: runtimeCall } as unknown as SshMcpRuntime,
    }),
  })
  expect(runtimeCall.mock.calls.map(([name]) => name)).toEqual(['list_sessions', 'exec'])
  expect(fetcher.mock.calls.map(([url]) => url)).toEqual(Array(4).fill('https://example.test/gateway/v1/responses'))
  expect(fetcher.mock.calls.slice(1).map(([, init]) => init.body)).toEqual(Array(3).fill(fetcher.mock.calls[1][1].body))
  const followUp = JSON.parse(fetcher.mock.calls[1][1].body)
  expect(followUp.input.slice(-3)).toEqual([
    reasoning,
    { type: 'function_call', name: call.name, call_id: call.call_id, arguments: call.arguments },
    { type: 'function_call_output', call_id: call.call_id, output: 'fixture-host' },
  ])
  expect(result).toMatchObject({ content: '完成。', reasoningContent: 'Check the host.',
    usage: { promptTokens: 200, completionTokens: 30, cachedPromptTokens: 120, reasoningTokens: 10 } })
  expect(result.segments).toEqual([
    { kind: 'reasoning', text: 'Check the host.' },
    { kind: 'tool', runId: 'call_fixture' },
    { kind: 'content', text: '完成。' },
  ])
  expect(save.mock.lastCall?.[0]).toMatchObject({ status: 'completed', segments: result.segments })
  expect(emit).toHaveBeenCalledWith({ type: 'model-status', value: 'tool-input' })
  expect(emit).toHaveBeenCalledWith({ type: 'model-retry', value: { attempt: 1, limit: 2 } })
  expect(emit).toHaveBeenCalledWith({ type: 'model-retry', value: { attempt: 2, limit: 2, discard: {
    content: partialText.length, reasoning: partialReasoning.length,
  } } })
  const differentScope = responsesProvider.buildRequest({ ...settings, apiKey: 'different-key' }, result.apiMessages || [], { tools: [] })
  expect(JSON.parse(differentScope.body).input).not.toContainEqual(reasoning)
})

it('does not run tools if the stream stops after the tool item or completes with malformed arguments', async () => {
  const runtimeCall = vi.fn()
  const run = () => runAiChatStream({
    settings, sessionId, requestId: 'truncated-reply', messages: [user],
    emit: () => {}, sshMcpRuntime: { call: async (name: string) => name === 'list_sessions' ? {} : runtimeCall(name) } as unknown as SshMcpRuntime,
  })
  const fetcher = vi.fn().mockResolvedValueOnce(sse(callEvents)).mockResolvedValueOnce(sse(callEvents))
    .mockResolvedValueOnce(sse(callEvents)).mockResolvedValueOnce(sse([
    ...callEvents,
    { type: 'response.completed', response: { status: 'completed', output: [reasoning, { ...call, arguments: '{"command":' }] } },
  ]))
  vi.stubGlobal('fetch', fetcher)
  await expect(run()).rejects.toThrow()
  await expect(run()).rejects.toThrow()
  expect(runtimeCall).not.toHaveBeenCalled()
  expect(fetcher).toHaveBeenCalledTimes(4)
})

it('parses regular completions, refusals and output limits', () => {
  expect(responsesProvider.parseResponse(settings, { status: 'completed', output: [message], usage })).toMatchObject({
    content: '完成。', usage: { promptTokens: 100, cachedPromptTokens: 60, completionTokens: 15, reasoningTokens: 5 },
  })
  const refusal = { ...message, content: [{ type: 'refusal', refusal: 'Request refused.' }] }
  expect(responsesProvider.parseResponse(settings, { status: 'completed', output: [refusal] }).content).toBe('Request refused.')
  expect(responsesProvider.parseResponse(settings, { status: 'incomplete', incomplete_details: { reason: 'max_output_tokens' } }).finishReason).toBe('length')
})
