import { AI_REASONING_EFFORTS, type AiOpenAiProtocol, type AiProviderProtocol, type AiReasoningEffort } from './types/ai'

export function reasoningEfforts(protocol?: AiProviderProtocol): readonly AiReasoningEffort[] {
  return protocol === 'anthropic' ? AI_REASONING_EFFORTS.filter(level => level !== 'none' && level !== 'minimal') : AI_REASONING_EFFORTS
}

export function readReasoningEffort(value: unknown, protocol?: AiProviderProtocol): AiReasoningEffort | undefined {
  return reasoningEfforts(protocol).find(level => level === value)
}

export function normalizeAiProviderProtocol(value: unknown): AiProviderProtocol {
  if (value == null || value === '' || value === 'openai') return 'openai'
  if (value === 'anthropic' || value === 'openai-responses') return value
  throw new Error('Unsupported AI provider protocol')
}

export function readAiOpenAiProtocol(value: unknown): AiOpenAiProtocol | undefined {
  return value === 'openai' || value === 'openai-responses' ? value : undefined
}

export function resolveAiConversationProtocol(protocol: AiProviderProtocol | undefined, override: unknown): AiProviderProtocol {
  const configured = normalizeAiProviderProtocol(protocol)
  return configured === 'anthropic' ? configured : readAiOpenAiProtocol(override) ?? configured
}

export function defaultAiProviderBaseUrl(protocol: AiProviderProtocol): string {
  return protocol === 'anthropic' ? 'https://api.anthropic.com/v1' : 'https://api.openai.com/v1'
}
