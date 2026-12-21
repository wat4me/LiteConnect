import { t } from '../../i18n'
import { clampContextWindowTokens } from '../../../shared/aiContext'
import { AI_REASONING_EFFORTS, type AiDiscoveredModel } from '../../../shared/types/ai'
import { cleanCapabilities } from '../../../shared/aiModelCapabilities'

function readCapabilities(item: any) {
  const capabilities = item.capabilities
  const effort = capabilities?.effort
  const levels = item.supported_reasoning_efforts ?? item.reasoning_efforts ?? capabilities?.reasoning_efforts
  const supported = AI_REASONING_EFFORTS.filter(level => effort?.[level]?.supported === true)
  const modalities = item.architecture?.input_modalities ?? item.input_modalities
  const images = capabilities?.image_input?.supported ?? item.supports_images ??
    (Array.isArray(modalities) && modalities.length ? modalities.includes('image') : undefined)
  const output = item.max_output_tokens ?? item.max_completion_tokens ?? item.top_provider?.max_completion_tokens ?? item.limit?.output
  return cleanCapabilities({
    images,
    output: typeof output === 'string' && /^\d+$/.test(output) ? Number(output) : output,
    efforts: effort?.supported === false || item.supports_reasoning === false ? []
      : supported.length ? supported : levels,
  })
}

export function parseProviderModels(data: any, contextFields: readonly string[]): AiDiscoveredModel[] {
  if (!Array.isArray(data?.data)) throw new Error(t('notice.modelListInvalid'))
  const models = new Map<string, AiDiscoveredModel>()
  for (const item of data.data) {
    if (typeof item?.id !== 'string' || !item.id.trim()) continue
    const id = item.id.trim()
    // Full input context fields only; max_tokens normally means output limits.
    const raw = [...contextFields.map(field => item[field]), item.context_window_tokens, item.max_context_length,
      item.top_provider?.context_length, item.limit?.context, item.max_input_tokens]
      .map(value => typeof value === 'string' && /^\d+$/.test(value.trim()) ? Number(value) : value)
      .find(value => Number.isSafeInteger(value) && value >= 4096)
    const contextWindowTokens = clampContextWindowTokens(raw)
    const capabilities = readCapabilities(item)
    const entry: AiDiscoveredModel = models.get(id) ?? { id }
    if (contextWindowTokens) entry.contextWindowTokens = contextWindowTokens
    if (capabilities) entry.capabilities = { ...entry.capabilities, ...capabilities }
    models.set(id, entry)
  }
  return [...models.values()]
}
