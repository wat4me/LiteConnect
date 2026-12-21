import { describe, expect, it } from 'vitest'
import { lookupModelsDevContext, lookupModelsDevOutput, matchCatalogModel } from './modelsDevContext'

describe('lookupModelsDevContext', () => {
  it.each([
    ['relay/openai/GPT_5_4_2026-03-05(xhigh)', 'gpt-5.4'],
    ['【线路一】GPT5.4 Mini-high', 'gpt-5.4-mini'],
    ['[VIP] Claude Sonnet 4.6 Thinking', 'claude-sonnet-4-6'],
    ['anthropic/claude-4.6-opus:free', 'claude-opus-4-6'],
    ['us.anthropic.claude-3-5-sonnet-20241022-v2:0', 'claude-3-5-sonnet-20241022'],
    ['google:gemini-3-1-flash-lite-preview', 'gemini-3.1-flash-lite-preview'],
    ['deepseek/DeepSeek_V3_2:online', 'deepseek-v3.2'],
    ['kimi-k2-thinking:free', 'kimi-k2-thinking'],
    ['gpt-5.1-codex-max:nitro', 'gpt-5.1-codex-max'],
    ['gpt-4o-2024-05-13-high', 'gpt-4o-2024-05-13'],
  ])('resolves %s to %s for both context and output', (alias, id) => {
    expect(matchCatalogModel(alias)).toEqual({ id, alias: true, tokens: lookupModelsDevContext(id) })
    expect(lookupModelsDevOutput(alias)).toBe(lookupModelsDevOutput(id))
  })

  it('preserves exact variants and rejects fuzzy prefixes and unknown capacities', () => {
    expect(matchCatalogModel('openai/gpt-4o-2024-05-13')?.alias).toBe(false)
    expect(lookupModelsDevOutput('gpt-4o-2024-05-13-high')).toBe(4096)
    for (const id of ['gpt-5.40', 'gpt-54', 'gpt-5.4-128k', '[32k]gpt-5.4', 'custom-gpt-4o', 'gpt-4o-local', 'unknown-high']) {
      expect(matchCatalogModel(id)).toBeUndefined()
    }
  })
  it('matches full ids and short names', () => {
    expect(lookupModelsDevContext('openai/gpt-4o')).toBe(128_000)
    expect(lookupModelsDevContext('GPT-4o')).toBe(128_000)
    expect(lookupModelsDevContext('deepseek/deepseek-chat')).toBe(1_000_000)
    expect(lookupModelsDevContext('unknown-model')).toBeUndefined()
    expect(lookupModelsDevContext('')).toBeUndefined()
  })
})

describe('lookupModelsDevOutput', () => {
  it('matches advertised per-reply output limits', () => {
    expect(lookupModelsDevOutput('openai/gpt-4o')).toBe(16_384)
    expect(lookupModelsDevOutput('gpt-4o')).toBe(16_384)
    expect(lookupModelsDevOutput('deepseek/deepseek-chat')).toBe(384_000)
    expect(lookupModelsDevOutput('unknown-model')).toBeUndefined()
    expect(lookupModelsDevOutput('')).toBeUndefined()
  })
})
