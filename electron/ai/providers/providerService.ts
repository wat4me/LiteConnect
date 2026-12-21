import { t } from '../../i18n'
import { readReasoningEffort } from '../../../shared/aiProviderProtocol'
import type { AiDiscoveredModel, AiResolvedConfig, AiProviderTestConfig } from '../../../shared/types/ai'
import { getAiProviderAdapter } from './registry'
import type { AiProviderCredentials } from './types'

/** Network orchestration shared by providers; adapters own their model schemas. */
export async function listAiProviderModels(provider: AiProviderCredentials): Promise<AiDiscoveredModel[]> {
  const adapter = getAiProviderAdapter(provider.protocol)
  if (!provider.apiKey?.trim()) throw new Error('AI API key is required')
  // Validate the endpoint before opening the timeout scope.
  adapter.modelsRequest(provider)
  const controller = new AbortController()
  const timeout = setTimeout(() => controller.abort(), 15_000)
  try {
    const models = new Map<string, AiDiscoveredModel>()
    const cursors = new Set<string>()
    let cursor: string | undefined
    do {
      const request = adapter.modelsRequest(provider, cursor)
      const response = await fetch(request.url, { headers: request.headers, signal: controller.signal })
      if (!response.ok) throw new Error(t('notice.fetchModelsFailed', { status: response.status }))
      const page = adapter.parseModelsPage(await response.json())
      for (const model of page.models) {
        const previous = models.get(model.id)
        models.set(model.id, { ...previous, ...model, ...(model.capabilities
          ? { capabilities: { ...previous?.capabilities, ...model.capabilities } } : {}) })
      }
      cursor = page.nextCursor
      if (cursor) {
        if (cursors.has(cursor) || cursors.size >= 100) throw new Error('Invalid AI model pagination')
        cursors.add(cursor)
      }
    } while (cursor)
    return [...models.values()].sort((a, b) => a.id.localeCompare(b.id))
  } catch (error: any) {
    if (error?.name === 'AbortError') throw new Error(t('notice.fetchModelsTimeout'))
    throw error
  } finally {
    clearTimeout(timeout)
  }
}

export async function testAiProviderConfig(provider: AiProviderTestConfig): Promise<void> {
  if (!provider || typeof provider !== 'object') throw new Error('Invalid AI provider')
  const adapter = getAiProviderAdapter(provider.protocol)
  const apiKey = typeof provider.apiKey === 'string' ? provider.apiKey.trim() : ''
  const model = typeof provider.model === 'string' ? provider.model.trim() : ''
  if (!apiKey) throw new Error('AI API key is required')
  if (!model) throw new Error('AI model is required')
  const reasoningEffort = readReasoningEffort(provider.reasoningEffort, provider.protocol)
  const settings: AiResolvedConfig = { ...provider, apiKey, model, reasoningEffort, systemPrompt: '', temperature: 0 }
  const request = adapter.buildRequest(settings, [{ role: 'user', content: 'ping' }], { maxTokens: 1, temperature: 0, stream: false })
  const controller = new AbortController()
  const timeout = setTimeout(() => controller.abort(), 15_000)
  try {
    const response = await fetch(request.url, {
      method: 'POST', headers: request.headers, body: request.body, signal: controller.signal,
    })
    const body = await response.text()
    let data
    try { data = JSON.parse(body) } catch { /* Some gateways return plain text errors. */ }
    if (response.ok && !data?.error && data?.status !== 'failed') {
      if (reasoningEffort && !Array.isArray(data?.choices) && !Array.isArray(data?.output) && !Array.isArray(data?.content)) {
        throw new Error(t('ai.responseIncomplete'))
      }
      return
    }
    const detail = body.replace(/\s+/g, ' ').slice(0, 300)
    if (reasoningEffort && (response.status === 400 || response.status === 422 || response.ok)
        && /reasoning[_ .-]?effort|output_config[. ]effort|\beffort\b|adaptive thinking/i.test(detail)
        && /unsupported|not supported|does not support|invalid|unknown|not allowed|not permitted|must be|expected|不支持|无效/i.test(detail)) {
      throw new Error('AI_EFFORT_UNSUPPORTED')
    }
    throw new Error(`AI provider returned HTTP ${response.status}${detail ? `: ${detail}` : ''}`)
  } catch (error: any) {
    if (error?.name === 'AbortError') throw new Error('AI provider connection timed out')
    throw error
  } finally {
    clearTimeout(timeout)
  }
}
