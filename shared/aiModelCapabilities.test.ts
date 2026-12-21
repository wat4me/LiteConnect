import { expect, it } from 'vitest'
import { parseAiModel } from './aiContext'
import { resolveModelCapabilities } from './aiModelCapabilities'
import { resolveAutoOutputReserveTokens } from './aiContextPressure'

it('narrows effort options by normalized model while leaving unknown gateways configurable', () => {
  expect(resolveModelCapabilities({ id: 'proxy/GPT_5_4_mini-high' })).toMatchObject({
    levels: ['none', 'low', 'medium', 'high', 'xhigh'], effortSource: 'catalog', images: true,
  })
  expect(resolveModelCapabilities({ id: 'anthropic/claude-opus-4.6' }, 'anthropic').levels)
    .toEqual(['low', 'medium', 'high', 'max'])
  expect(resolveModelCapabilities({ id: 'gpt-4o' }).levels).toEqual([])
  expect(resolveModelCapabilities({ id: 'unknown' })).toMatchObject({ effortSource: 'unknown', images: false })
  expect(resolveModelCapabilities({ id: 'unknown' }).levels).toHaveLength(7)
})

it('uses provider declarations before catalog estimates and respects manual image overrides', () => {
  const model = parseAiModel({ id: 'gpt-4o', capabilities: { modelId: 'gpt-4o', images: false, efforts: ['high', 'low', 'low', 'bad'], output: 8192 } })!
  const info = resolveModelCapabilities(model)
  expect(info).toMatchObject({ levels: ['low', 'high'], effortSource: 'provider', images: false, imageSource: 'provider' })
  expect(resolveAutoOutputReserveTokens({ model: model.id, providerOutputTokens: info.providerOutputTokens })).toBe(8192)
  expect(resolveModelCapabilities({ ...model, supportsImages: true }).images).toBe(true)
  expect(resolveModelCapabilities({ ...model, id: 'other' }).effortSource).toBe('unknown')
  expect(parseAiModel({ ...model, id: 'other' })?.capabilities).toBeUndefined()
})

it('only reuses a test result for the exact model, protocol and selected effort', () => {
  const model = parseAiModel({ id: 'x', reasoningEffort: 'high', effortCheck: {
    modelId: 'x', protocol: 'openai', level: 'high', accepted: false,
  } })!
  expect(resolveModelCapabilities(model).accepted).toBe(false)
  expect(resolveModelCapabilities(model, 'openai-responses').accepted).toBeUndefined()
  expect(resolveModelCapabilities({ ...model, reasoningEffort: 'low' }).accepted).toBeUndefined()
  expect(resolveModelCapabilities({ ...model, id: 'y' }).accepted).toBeUndefined()
})
