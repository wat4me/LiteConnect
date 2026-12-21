import { matchCatalogModel } from './modelsDevContext'
import { readReasoningEffort, reasoningEfforts } from './aiProviderProtocol'
import { AI_REASONING_EFFORTS, type AiModel, type AiModelCapabilities, type AiProviderProtocol } from './types/ai'

/** Only use known variants. A protocol supported by a gateway does not identify its model. */
function catalogCapabilities(model: string, protocol?: AiProviderProtocol): AiModelCapabilities {
  const id = matchCatalogModel(model)?.id.split('/').at(-1) || ''
  if (/^claude-(?:opus|sonnet|haiku|3)-/.test(id)) {
    if (protocol !== 'anthropic') return { images: true }
    if (/^claude-(opus|sonnet)-4-6$/.test(id)) return { images: true, efforts: ['low', 'medium', 'high', 'max'] }
    if (/^claude-(opus|sonnet|haiku)-(4-[78]|5-5)$/.test(id)) return { images: true, efforts: [...reasoningEfforts(protocol)] }
    // The native adapter pairs effort with adaptive thinking.
    if (/^claude-(3-|.*-4-[015])/.test(id)) return { images: true, efforts: [] }
    return { images: true }
  }
  if (protocol === 'anthropic') return {}
  if (/^gpt-(4o|4\.1)(-mini|-nano|-20\d\d-\d\d-\d\d)?$/.test(id)) return { images: true, efforts: [] }
  if (/^gpt-3\.5-/.test(id)) return { images: false, efforts: [] }
  if (/^gpt-5(-mini|-nano)?$/.test(id)) return { images: true, efforts: ['minimal', 'low', 'medium', 'high'] }
  if (id === 'gpt-5.1') return { images: true, efforts: ['none', 'low', 'medium', 'high'] }
  if (/^gpt-5\.(2|4|4-mini|4-nano|5)$/.test(id)) return { images: true, efforts: ['none', 'low', 'medium', 'high', 'xhigh'] }
  if (/^gpt-5\.[23]-codex$/.test(id)) return { images: true, efforts: ['low', 'medium', 'high', 'xhigh'] }
  if (/^(o1|o3|o3-mini|o4-mini)$/.test(id)) return { images: id !== 'o3-mini', efforts: ['low', 'medium', 'high'] }
  return {}
}

export function cleanCapabilities(raw?: AiModelCapabilities): AiModelCapabilities | undefined {
  if (!raw || typeof raw !== 'object') return
  const result: AiModelCapabilities = {}
  if (typeof raw.images === 'boolean') result.images = raw.images
  if (typeof raw.output === 'number' && Number.isSafeInteger(raw.output) && raw.output > 0) result.output = raw.output
  if (Array.isArray(raw.efforts)) {
    const levels = AI_REASONING_EFFORTS.filter(level => raw.efforts!.includes(level))
    if (levels.length || !raw.efforts.length) result.efforts = levels
  }
  return Object.keys(result).length ? result : undefined
}

export function resolveModelCapabilities(model: AiModel, protocol?: AiProviderProtocol) {
  const provider = model.capabilities?.modelId === model.id.trim() ? model.capabilities : undefined
  const catalog = catalogCapabilities(model.id, protocol)
  const levels = provider?.efforts ?? catalog.efforts
  const check = model.effortCheck
  return {
    levels: reasoningEfforts(protocol).filter(level => !levels || levels.includes(level)),
    effortSource: provider?.efforts ? 'provider' : catalog.efforts ? 'catalog' : 'unknown',
    images: model.supportsImages ?? provider?.images ?? catalog.images ?? false,
    imageSource: model.supportsImages !== undefined ? 'manual' : provider?.images !== undefined ? 'provider' : catalog.images !== undefined ? 'catalog' : 'unknown',
    providerOutputTokens: provider?.output,
    accepted: check && check.modelId === model.id.trim() && check.protocol === (protocol ?? 'openai')
      && check.level === model.reasoningEffort ? check.accepted : undefined,
  }
}

export function parseModelCapabilities(model: AiModel, raw: AiModel) {
  const capabilities = raw.capabilities
  const cleaned = cleanCapabilities(capabilities)
  if (capabilities?.modelId === model.id && cleaned) model.capabilities = { modelId: model.id, ...cleaned }
  const check = raw.effortCheck
  if (check?.modelId === model.id && ['openai', 'openai-responses', 'anthropic'].includes(check.protocol)
      && readReasoningEffort(check.level, check.protocol) && typeof check.accepted === 'boolean') {
    model.effortCheck = { modelId: model.id, protocol: check.protocol, level: check.level, accepted: check.accepted }
  }
}
