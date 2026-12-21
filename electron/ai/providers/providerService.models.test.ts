import { afterEach, describe, expect, it, vi } from 'vitest'
import { getAiModelsUrl } from './openai'
import { listAiProviderModels } from './providerService'
import { parseAiModels, resolveModelContextWindow, modelContextSource } from '../../../shared/aiContext'

afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers() })

describe('provider model discovery', () => {
  it('reads gateway and native effort, vision and output metadata independently of context', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(Response.json({ data: [
      { id: 'a', max_output_tokens: 8192, capabilities: { effort: {
        supported: true, high: { supported: true }, max: { supported: false },
      }, image_input: { supported: true } } },
      { id: 'b', architecture: { input_modalities: ['text'] }, supported_reasoning_efforts: ['minimal', 'medium'] },
      { id: 'b', top_provider: { max_completion_tokens: 4096 } },
      { id: 'c', supports_reasoning: false },
      { id: 'd', supported_reasoning_efforts: ['unknown'], max_output_tokens: -1 },
    ] })))
    expect(await listAiProviderModels({ baseUrl: 'https://example.test', apiKey: 'test' })).toEqual([
      { id: 'a', capabilities: { images: true, efforts: ['high'], output: 8192 } },
      { id: 'b', capabilities: { images: false, efforts: ['minimal', 'medium'], output: 4096 } },
      { id: 'c', capabilities: { efforts: [] } }, { id: 'd' },
    ])
  })
  it('uses the configured API prefix without adding another v1', () => {
    expect(getAiModelsUrl('https://example.com/v1/')).toBe('https://example.com/v1/models')
    expect(getAiModelsUrl('https://example.com')).toBe('https://example.com/models')
    expect(getAiModelsUrl('https://example.com/proxy/v1/chat/completions')).toBe('https://example.com/proxy/v1/models')
    expect(() => getAiModelsUrl('file:///secret')).toThrow()
  })
  it('authenticates and deduplicates valid IDs without inventing model metadata', async () => {
    const fetcher = vi.fn().mockResolvedValue(new Response(JSON.stringify({ data: [{ id: ' b ' }, { id: 'a' }, { id: 'a' }, {}, null] })))
    vi.stubGlobal('fetch', fetcher)
    expect(await listAiProviderModels({ baseUrl: 'https://example.com/v1', apiKey: ' key ' })).toEqual([{ id: 'a' }, { id: 'b' }])
    expect(fetcher).toHaveBeenCalledWith('https://example.com/v1/models', expect.objectContaining({ headers: { Authorization: 'Bearer key' } }))
  })
  it('rejects unsupported responses and does not expose response bodies', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response('private detail', { status: 401 })))
    await expect(listAiProviderModels({ baseUrl: 'https://example.com', apiKey: 'key' })).rejects.toThrow('HTTP 401')
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response('{}')))
    await expect(listAiProviderModels({ baseUrl: 'https://example.com', apiKey: 'key' })).rejects.toThrow()
  })
  it('times out a stalled request', async () => {
    vi.useFakeTimers()
    vi.stubGlobal('fetch', vi.fn((_url, init) => new Promise((_resolve, reject) => {
      init.signal.addEventListener('abort', () => reject(Object.assign(new Error(), { name: 'AbortError' })))
    })))
    const result = expect(listAiProviderModels({ baseUrl: 'https://example.com', apiKey: 'key' })).rejects.toThrow()
    await vi.advanceTimersByTimeAsync(15000)
    await result
  })
  it('preserves display names and explicit context while keeping the API ID', () => {
    expect(parseAiModels([{ id: 'api-model', displayName: ' Short ', contextWindowTokens: 64000 }])).toEqual([{ id: 'api-model', displayName: 'Short', contextWindowTokens: 64000 }])
  })
  it('reads explicit full context metadata and ignores output limits and invalid values', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify({ data: [
      { id: 'a', context_length: 128000 }, { id: 'b', max_model_len: 64000 },
      { id: 'c', context_window: 32000 }, { id: 'd', max_tokens: 8192 },
      { id: 'e', context_length: -1 }, { id: 'f', context_length: 'unknown' },
      { id: 'g', top_provider: { context_length: '65536' } }, { id: 'h', limit: { context: 32768, output: 8192 } },
      { id: 'i', max_input_tokens: 96000 }, { id: 'j', context_length: 64000, max_input_tokens: 32000 },
    ] }))))
    expect(await listAiProviderModels({ baseUrl: 'https://example.com', apiKey: 'key' })).toEqual([
      { id: 'a', contextWindowTokens: 128000 }, { id: 'b', contextWindowTokens: 64000 },
      { id: 'c', contextWindowTokens: 32000 }, { id: 'd' }, { id: 'e' }, { id: 'f' },
      { id: 'g', contextWindowTokens: 65536 }, { id: 'h', contextWindowTokens: 32768, capabilities: { output: 8192 } },
      { id: 'i', contextWindowTokens: 96000 }, { id: 'j', contextWindowTokens: 64000 },
    ])
  })
  it('uses the same alias for UI and runtime without renaming models or overriding the gateway', () => {
    const id = 'proxy/GPT-5.4-mini-high'
    const models = parseAiModels([id, 'gpt-5.4-mini'])
    expect(models.map(item => item.id)).toEqual([id, 'gpt-5.4-mini'])
    expect(modelContextSource(models[0])).toEqual({ source: 'alias', catalogId: 'gpt-5.4-mini', tokens: 400000 })
    expect(resolveModelContextWindow({ model: id, models })).toBe(400000)
    models[0].contextMetadata = { modelId: id, tokens: 64000 }
    expect(resolveModelContextWindow({ model: id, models })).toBe(64000)
    expect(modelContextSource(models[0]).source).toBe('provider')
    expect(modelContextSource({ id: 'gpt_5_4_128k' })).toEqual({ source: 'name', tokens: 128000 })
  })
  it('preserves provider metadata across settings parsing and prioritizes manual limits', () => {
    const model = { id: 'custom', contextMetadata: { modelId: 'custom', tokens: 64000 } }
    expect(parseAiModels([model])).toEqual([model])
    expect(resolveModelContextWindow({ model: 'custom', models: [model] })).toBe(64000)
    expect(modelContextSource(model)).toEqual({ source: 'provider', tokens: 64000 })
    const manual = { ...model, contextWindowTokens: 32000 }
    expect(resolveModelContextWindow({ model: 'custom', models: [manual] })).toBe(32000)
    expect(modelContextSource(manual).source).toBe('manual')
    expect(parseAiModels([{ ...model, id: 'changed' }])).toEqual([{ id: 'changed' }])
    expect(modelContextSource({ ...model, id: 'changed' }).source).toBe('fallback')
    expect(modelContextSource({ id: 'custom-128k' }).source).toBe('name')
    expect(modelContextSource({ id: 'gpt-4o' }).source).toBe('catalog')
  })
})
