import { expect, it, vi } from 'vitest'
import type { AiResolvedConfig } from '../../../shared/types/ai'
import { getAiProviderAdapter } from '../providers/registry'
import { testAiProviderConfig } from '../providers/providerService'

const config: AiResolvedConfig = {
  baseUrl: 'https://example.test/v1', apiKey: 'fixture', model: 'custom', systemPrompt: '', temperature: 0.7,
}

it.each([
  [400, 'Unsupported parameter: reasoning_effort', 'AI_EFFORT_UNSUPPORTED'],
  [422, 'output_config.effort must be low', 'AI_EFFORT_UNSUPPORTED'],
  [200, 'invalid reasoning_effort', 'AI_EFFORT_UNSUPPORTED'],
  [401, 'invalid credentials', 'HTTP 401'],
  [429, 'try later', 'HTTP 429'],
  [400, 'max_completion_tokens must be positive', 'HTTP 400'],
] as const)('distinguishes effort rejection from unrelated HTTP %s errors (%s)', async (status, message, expected) => {
  const fetch = vi.fn(async () => Response.json({ error: { message } }, { status }))
  vi.stubGlobal('fetch', fetch)
  try {
    await expect(testAiProviderConfig({ ...config, reasoningEffort: 'high' })).rejects.toThrow(expected)
    expect(fetch).toHaveBeenCalledOnce()
  } finally {
    vi.unstubAllGlobals()
  }
})

it.each([true, false])('uses native effort fields and preserves output limits (stream=%s)', stream => {
  function body(protocol: AiResolvedConfig['protocol'], reasoningEffort?: AiResolvedConfig['reasoningEffort']) {
    const request = getAiProviderAdapter(protocol).buildRequest(
      { ...config, protocol, reasoningEffort }, [{ role: 'user', content: 'test' }], { stream, maxTokens: 4096 },
    )
    return JSON.parse(request.body)
  }
  const chat = body('openai', 'none')
  expect(chat).toMatchObject({ reasoning_effort: 'none', max_completion_tokens: 4096 })
  expect(chat).not.toHaveProperty('temperature')
  expect(chat).not.toHaveProperty('max_tokens')
  expect(body('openai-responses', 'xhigh')).toMatchObject({ reasoning: { effort: 'xhigh' }, max_output_tokens: 4096 })
  expect(body('anthropic', 'high')).toMatchObject({ thinking: { type: 'adaptive' }, output_config: { effort: 'high' }, max_tokens: 4096 })
  expect(body('openai')).toMatchObject({ temperature: 0.7, max_tokens: 4096 })
  expect(body('openai')).not.toHaveProperty('reasoning_effort')
  expect(body('openai-responses')).not.toHaveProperty('reasoning')
  expect(body('anthropic')).not.toHaveProperty('thinking')
  expect(body('anthropic')).not.toHaveProperty('output_config')
})

it('tests the configured model effort without sending OpenAI-only levels to Claude', async () => {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json({ choices: [{ message: { content: 'ok' } }] }))
  vi.stubGlobal('fetch', fetch)
  try {
    await testAiProviderConfig({ ...config, reasoningEffort: 'low' })
    await testAiProviderConfig({ ...config, protocol: 'anthropic', reasoningEffort: 'minimal' })
    expect(JSON.parse(String(fetch.mock.calls[0][1].body)).reasoning_effort).toBe('low')
    expect(JSON.parse(String(fetch.mock.calls[1][1].body))).not.toHaveProperty('output_config')
  } finally {
    vi.unstubAllGlobals()
  }
})
