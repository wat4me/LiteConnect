import { randomBytes } from 'crypto'
import { getDefaultAiSystemPrompt, resolveStoredAiSystemPrompt } from '../utils/constants'
import { t } from '../i18n'
import {
  clampContextWindowTokens,
  firstAiModelId,
  parseAiModels,
  resolveModelContextWindow,
} from '../../shared/aiContext'
import { normalizeAiToolRounds, DEFAULT_AI_TOOL_ROUNDS } from '../../shared/aiToolLimits'
import { sanitizeAiToolPermission, type AiToolPermissionMode } from '../../shared/aiToolPolicy'
import { normalizeAiHistoryMaxMessages, normalizeAiHistoryMaxThreads } from '../../shared/aiHistoryLimits'
import { defaultAiProviderBaseUrl, normalizeAiProviderProtocol, readReasoningEffort } from '../../shared/aiProviderProtocol'
import type { AiResolvedConfig } from '../../shared/types/ai'
import { resolveModelCapabilities } from '../../shared/aiModelCapabilities'

export type AiSettingsSnapshot = {
  maxToolRounds: number
  providers: any[]
  activeProviderId: string | null
  activeModel: string
  systemPrompt: string
  temperature: number
  contextWindowTokens?: number
  toolPermission: AiToolPermissionMode
  approvalNotifications: boolean
  historyMaxThreads: number
  historyMaxMessages: number
}

export type AiResolvedSettings = AiResolvedConfig & { maxToolRounds: number; toolPermission: AiToolPermissionMode }

type Secrets = {
  encrypt: (value: string) => Promise<string>
  decryptOrEmpty: (value: string) => Promise<string>
}

/** AI settings projection and persistence rules; the parent store owns the actual write. */
export class AiSettingsService {
  constructor(
    private readonly storedSettings: () => Record<string, any>,
    private readonly save: () => Promise<void>,
    private readonly secrets: Secrets,
  ) {}

  getPreferences(): Pick<AiSettingsSnapshot, 'toolPermission' | 'approvalNotifications' | 'historyMaxThreads' | 'historyMaxMessages'> {
    const ai = this.storedSettings().ai
    return {
      toolPermission: sanitizeAiToolPermission(ai?.toolPermission),
      approvalNotifications: ai?.approvalNotifications !== false,
      historyMaxThreads: normalizeAiHistoryMaxThreads(ai?.historyMaxThreads),
      historyMaxMessages: normalizeAiHistoryMaxMessages(ai?.historyMaxMessages),
    }
  }

  async getAiSettings(): Promise<AiSettingsSnapshot> {
    const ai = this.storedSettings().ai
    if (!ai || !Array.isArray(ai.providers) || ai.providers.length === 0) {
      return this.getDefaultAiSettings()
    }
    const providers = await Promise.all(ai.providers.map((p: any) => this.normalizeAiProvider(p)))
    const activeProviderId = typeof ai.activeProviderId === 'string' && ai.activeProviderId
      ? ai.activeProviderId
      : (providers[0]?.id ?? null)
    const activeProvider = providers.find((p: any) => p.id === activeProviderId) || providers[0]
    const activeModel = typeof ai.activeModel === 'string' && ai.activeModel.trim()
      ? ai.activeModel
      : (firstAiModelId(activeProvider?.models) || 'gpt-4o-mini')
    return {
      providers,
      activeProviderId,
      activeModel,
      systemPrompt: resolveStoredAiSystemPrompt(ai.systemPrompt),
      temperature: this.clampAiTemperature(ai.temperature),
      maxToolRounds: normalizeAiToolRounds(ai.maxToolRounds),
      contextWindowTokens: clampContextWindowTokens(ai.contextWindowTokens),
      ...this.getPreferences(),
    }
  }

  async setAiSettings(settings: any): Promise<void> {
    const stored = this.storedSettings()
    const providers = Array.isArray(settings.providers) ? settings.providers : []
    const sealedProviders = await Promise.all(providers.map(async (p: any) => {
      const apiKey = typeof p.apiKey === 'string' ? p.apiKey : ''
      return {
        id: typeof p.id === 'string' && p.id ? p.id : randomBytes(6).toString('hex'),
        name: typeof p.name === 'string' && p.name.trim() ? p.name.trim() : t('common.unnamedProvider'),
        baseUrl: typeof p.baseUrl === 'string' ? p.baseUrl.trim() : '',
        protocol: normalizeAiProviderProtocol(p.protocol),
        apiKey: await this.secrets.encrypt(apiKey),
        apiKeyEncrypted: !!apiKey,
        models: parseAiModels(p.models),
      }
    }))
    stored.ai = {
      providers: sealedProviders,
      activeProviderId: typeof settings.activeProviderId === 'string' ? settings.activeProviderId : (providers[0]?.id ?? null),
      activeModel: typeof settings.activeModel === 'string' ? settings.activeModel.trim() : '',
      systemPrompt: resolveStoredAiSystemPrompt(settings.systemPrompt),
      temperature: this.clampAiTemperature(settings.temperature),
      maxToolRounds: normalizeAiToolRounds(settings.maxToolRounds ?? stored.ai?.maxToolRounds),
      // Keep reading leftover global value; new saves omit it when unset.
      contextWindowTokens: clampContextWindowTokens(settings.contextWindowTokens),
      toolPermission: sanitizeAiToolPermission(settings.toolPermission ?? stored.ai?.toolPermission),
      approvalNotifications:
        typeof settings.approvalNotifications === 'boolean'
          ? settings.approvalNotifications
          : stored.ai?.approvalNotifications !== false,
      historyMaxThreads: normalizeAiHistoryMaxThreads(
        settings.historyMaxThreads ?? stored.ai?.historyMaxThreads,
      ),
      historyMaxMessages: normalizeAiHistoryMaxMessages(
        settings.historyMaxMessages ?? stored.ai?.historyMaxMessages,
      ),
    }
    await this.save()
  }

  async switchAiModel(providerId: string, model: string): Promise<AiSettingsSnapshot> {
    const ai = this.storedSettings().ai
    if (!ai || !Array.isArray(ai.providers)) return this.getAiSettings()
    const provider = ai.providers.find((p: any) => p.id === providerId)
    if (!provider) return this.getAiSettings()
    ai.activeProviderId = providerId
    ai.activeModel = model.trim() || firstAiModelId(provider.models)
    await this.save()
    return this.getAiSettings()
  }

  getAiResolvedConfig(): Promise<AiResolvedSettings> {
    return this.resolveAiConfig()
  }

  /** Resolve a concrete provider/model, or fall back to the active pair. */
  async resolveAiConfig(providerId?: string | null, modelId?: string | null): Promise<AiResolvedSettings> {
    const settings = await this.getAiSettings()
    const requested = typeof providerId === 'string' && providerId ? settings.providers.find((p: any) => p.id === providerId) : undefined
    if (providerId && !requested) throw new Error(t('ai.missingProvider'))
    const provider = requested || settings.providers.find((p: any) => p.id === settings.activeProviderId) || settings.providers[0]
    if (!provider) {
      return {
        baseUrl: '',
        model: '',
        apiKey: '',
        systemPrompt: settings.systemPrompt,
        temperature: settings.temperature,
        maxToolRounds: settings.maxToolRounds,
        contextWindowTokens: settings.contextWindowTokens,
        toolPermission: settings.toolPermission,
      }
    }
    const models = parseAiModels(provider.models)
    const requestedModel = typeof modelId === 'string' ? modelId.trim() : ''
    if (requested && requestedModel && !models.some(item => item.id === requestedModel)) {
      throw new Error(t('ai.missingModel'))
    }
    const model = requested
      ? (requestedModel || firstAiModelId(provider.models))
      : (settings.activeModel || firstAiModelId(provider.models))
    if (!model) throw new Error(t('ai.needModel'))
    const selected = models.find(item => item.id === model)
    const capabilities = resolveModelCapabilities(selected ?? { id: model }, provider.protocol)
    return {
      reasoningEffort: readReasoningEffort(selected?.reasoningEffort, provider.protocol),
      supportsImages: capabilities.images,
      providerOutputTokens: capabilities.providerOutputTokens,
      maxOutputTokens: selected?.maxOutputTokens,
      compactionRetainTokens: selected?.compactionRetainTokens,
      baseUrl: provider.baseUrl,
      protocol: normalizeAiProviderProtocol(provider.protocol),
      model,
      apiKey: provider.apiKey,
      systemPrompt: settings.systemPrompt,
      temperature: settings.temperature,
      maxToolRounds: settings.maxToolRounds,
      contextWindowTokens: resolveModelContextWindow({
        model,
        models: provider.models,
        fallback: settings.contextWindowTokens,
      }),
      toolPermission: settings.toolPermission,
    }
  }

  private clampAiTemperature(raw: unknown): number {
    const n = typeof raw === 'number' ? raw : Number(raw)
    if (Number.isNaN(n)) return 0.7
    return Math.max(0, Math.min(2, Math.round(n * 100) / 100))
  }

  private getDefaultAiSettings(): AiSettingsSnapshot {
    return {
      providers: [],
      activeProviderId: null,
      activeModel: '',
      systemPrompt: getDefaultAiSystemPrompt(),
      temperature: 0.7,
      maxToolRounds: DEFAULT_AI_TOOL_ROUNDS,
      ...this.getPreferences(),
    }
  }

  private async normalizeAiProvider(p: any) {
    const rawApiKey = typeof p.apiKey === 'string' ? p.apiKey : ''
    const apiKey = p.apiKeyEncrypted ? await this.secrets.decryptOrEmpty(rawApiKey) : rawApiKey
    return {
      id: typeof p.id === 'string' && p.id ? p.id : randomBytes(6).toString('hex'),
      name: typeof p.name === 'string' && p.name.trim() ? p.name.trim() : t('common.unnamedProvider'),
      baseUrl: typeof p.baseUrl === 'string' && p.baseUrl.trim() ? p.baseUrl.trim() : defaultAiProviderBaseUrl(normalizeAiProviderProtocol(p.protocol)),
      protocol: normalizeAiProviderProtocol(p.protocol),
      apiKey,
      models: parseAiModels(p.models),
    }
  }
}
