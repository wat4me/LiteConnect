import { describe, expect, it, vi } from 'vitest'
import { AiSettingsService } from './aiSettingsService'

function createService(stored: Record<string, any>) {
  const save = vi.fn(async () => {})
  const service = new AiSettingsService(() => stored, save, {
    encrypt: async (value) => value ? `encrypted:${value}` : value,
    decryptOrEmpty: async (value) => value.replace(/^encrypted:/, ''),
  })
  return { service, save }
}

describe('AiSettingsService', () => {
  it('persists reasoning effort per model, ignores invalid levels and allows resetting to default', async () => {
    const stored: Record<string, any> = {}
    const { service } = createService(stored)
    await service.setAiSettings({ providers: [{
      id: 'p', name: 'Custom', baseUrl: 'https://example.test/v1', apiKey: '',
      models: [{ id: 'one', reasoningEffort: 'high' }, { id: 'two', reasoningEffort: 'none' }, { id: 'old', reasoningEffort: 'invalid' }],
    }], activeProviderId: 'p', activeModel: 'one' })
    const reopened = createService(stored).service
    expect((await reopened.getAiResolvedConfig()).reasoningEffort).toBe('high')
    expect((await reopened.resolveAiConfig('p', 'old')).reasoningEffort).toBeUndefined()
    await reopened.switchAiModel('p', 'two')
    expect((await reopened.getAiResolvedConfig()).reasoningEffort).toBe('none')
    const settings = await reopened.getAiSettings()
    delete settings.providers[0].models[1].reasoningEffort
    await reopened.setAiSettings(settings)
    expect((await reopened.getAiResolvedConfig()).reasoningEffort).toBeUndefined()
  })
  it('persists native protocol with encrypted keys and resolves it for chats and scheduled models', async () => {
    const stored: Record<string, any> = {}
    const { service } = createService(stored)
    await service.setAiSettings({ providers: [
      { id: 'old', name: 'Old', baseUrl: 'https://old.example/v1', apiKey: 'old-key', models: ['old'] },
      { id: 'claude', name: 'Claude', protocol: 'anthropic', baseUrl: 'https://api.anthropic.com/v1', apiKey: 'claude-key', models: ['claude-fixture'] },
    ], activeProviderId: 'old', activeModel: 'old' })
    expect((await service.getAiResolvedConfig()).protocol).toBe('openai')
    await expect(service.resolveAiConfig('claude', 'claude-fixture')).resolves.toMatchObject({ protocol: 'anthropic', apiKey: 'claude-key' })
    expect(stored.ai.providers[1]).toMatchObject({ protocol: 'anthropic', apiKey: 'encrypted:claude-key' })
    await service.switchAiModel('claude', 'claude-fixture')
    expect((await service.getAiResolvedConfig()).protocol).toBe('anthropic')
  })
  it('persists explicit image capability per model and resolves it after a model switch', async () => {
    const stored: Record<string, any> = {}
    const { service } = createService(stored)
    await service.setAiSettings({ providers: [{ id: 'p', name: 'Custom', baseUrl: 'https://example.test/v1', apiKey: '', models: [{ id: 'vision', supportsImages: true }, { id: 'text', supportsImages: false }] }], activeProviderId: 'p', activeModel: 'vision' })
    expect((await service.getAiSettings()).providers[0].models[0].supportsImages).toBe(true)
    expect((await service.getAiResolvedConfig()).supportsImages).toBe(true)
    await service.switchAiModel('p', 'text')
    expect((await service.getAiResolvedConfig()).supportsImages).toBe(false)
  })
  it('keeps API keys encrypted at rest and exposes plaintext to the AI runtime', async () => {
    const stored: Record<string, any> = {}
    const { service, save } = createService(stored)
    await service.setAiSettings({
      providers: [{ id: 'provider', name: 'Provider', baseUrl: 'https://api.example.test', apiKey: 'secret', models: ['model-a'] }],
      activeProviderId: 'provider',
      activeModel: 'model-a',
    })

    expect(save).toHaveBeenCalledTimes(1)
    expect(stored.ai.providers[0].apiKey).toBe('encrypted:secret')
    expect(stored.ai.providers[0].apiKeyEncrypted).toBe(true)
    expect((await service.getAiSettings()).providers[0].apiKey).toBe('secret')
    await expect(service.getAiResolvedConfig()).resolves.toMatchObject({
      baseUrl: 'https://api.example.test', model: 'model-a', apiKey: 'secret',
    })
  })

  it('resolves an explicit provider/model without changing the active pair', async () => {
    const stored: Record<string, any> = {}
    const { service } = createService(stored)
    await service.setAiSettings({
      providers: [
        { id: 'a', name: 'A', baseUrl: 'https://a.example', apiKey: 'alpha', models: ['a1'] },
        { id: 'b', name: 'B', baseUrl: 'https://b.example', apiKey: 'beta', models: ['b1', 'b2'] },
      ],
      activeProviderId: 'a', activeModel: 'a1',
    })
    await expect(service.resolveAiConfig('b', 'b2')).resolves.toMatchObject({ baseUrl: 'https://b.example', model: 'b2', apiKey: 'beta' })
    await expect(service.getAiResolvedConfig()).resolves.toMatchObject({ model: 'a1', apiKey: 'alpha' })
    await expect(service.resolveAiConfig('missing', 'x')).rejects.toThrow(/服务商/)
    await expect(service.resolveAiConfig('b', 'missing')).rejects.toThrow(/模型/)
  })

  it('preserves existing policy defaults when saving a partial update and persists a model switch', async () => {
    const stored: Record<string, any> = {
      ai: {
        providers: [{ id: 'provider', name: 'Provider', baseUrl: 'https://api.example.test', apiKey: '', models: ['model-a', 'model-b'] }],
        activeProviderId: 'provider', activeModel: 'model-a',
        toolPermission: 'readonly', approvalNotifications: false,
      },
    }
    const { service, save } = createService(stored)
    await service.setAiSettings({ providers: stored.ai.providers, activeProviderId: 'provider', activeModel: 'model-a' })
    expect(stored.ai.toolPermission).toBe('readonly')
    expect(stored.ai.approvalNotifications).toBe(false)

    const switched = await service.switchAiModel('provider', 'model-b')
    expect(switched.activeModel).toBe('model-b')
    expect(stored.ai.activeModel).toBe('model-b')
    expect(save).toHaveBeenCalledTimes(2)
  })
})
