import catalog from './modelsDevContext.json'

export const MODELS_DEV_SOURCE = catalog.source
export const MODELS_DEV_FETCHED_AT = catalog.fetchedAt

const contextById = catalog.context as Record<string, number>
const outputById = catalog.output as Record<string, number>

export function normalizeModelId(id: string): string {
  return id.trim().toLowerCase().replace(/_/g, '-')
}

// Keep numeric components separate: 5.1 must never collide with 5.10 or 51.
function aliasKey(id: string): string {
  return id.replace(/[\s.-]+/g, '-').replace(/([a-z])-(?=\d)/g, '$1')
}

// Only index unqualified names already published by the catalog. Ambiguous
// spellings must still be accessible by exact ID, never by a guessed alias.
const aliases = new Map<string, string | null>()
for (const id of Object.keys(contextById)) {
  if (id.includes('/')) continue
  const key = aliasKey(id)
  aliases.set(key, aliases.has(key) ? null : id)
}

/** Resolve metadata only. Never use this ID for routing, settings or API calls. */
export function matchCatalogModel(model?: string): { id: string; tokens: number; alias: boolean } | undefined {
  const raw = normalizeModelId(model || '')
  if (!raw) return
  const short = raw.slice(raw.lastIndexOf('/') + 1).trim()
  for (const id of [raw, short]) {
    if (isPositiveInt(contextById[id])) return { id, tokens: contextById[id], alias: false }
  }

  let candidate = short.normalize('NFKC').toLowerCase()
    .replace(/^(?:\[[^\]]{1,40}\]|【[^】]{1,40}】)\s*/, tag => /\d\s*[km]\b/.test(tag) ? tag : '')
    .replace(/^(?:(?:us|eu|apac|global)\.)?(?:anthropic|openai|google|deepseek|qwen|zai)[.:-](?=claude|gpt|gemini|deepseek|qwen|glm|o\d)/, '')

  // Try the most specific ID before removing each known routing decoration.
  // Never drop arbitrary suffixes such as "mini", "pro", or explicit window sizes.
  for (let step = 0; step < 5 && candidate; step++) {
    const reordered = candidate.replace(/^claude[- ](\d+[.-]\d+)[- ](opus|sonnet|haiku)\b/, 'claude-$2-$1')
    const id = isPositiveInt(contextById[candidate]) ? candidate : aliases.get(aliasKey(candidate)) ?? aliases.get(aliasKey(reordered))
    if (id) return { id, tokens: contextById[id], alias: true }
    const base = stripDecoration(candidate)
    if (base === candidate) break
    candidate = base.trim()
  }
}

function stripDecoration(id: string): string {
  const routed = id.replace(/(?::(?:free|nitro|floor|online|exacto)|-v\d+:\d+)$/, '')
  if (routed !== id) return routed
  const effort = id.replace(/[-: (\[](?:thinking|non-thinking|reasoning|none|minimal|low|medium|high|xhigh|max)[)\]]?$/, '')
  if (effort !== id) return effort
  if (!/^(?:gpt|claude|o\d)/.test(id)) return id
  return id.replace(/(?:-latest|[-@]20\d{2}-?(?:0[1-9]|1[0-2])-?(?:0[1-9]|[12]\d|3[01]))$/, '')
}

/** Advertised context window from the shipped models.dev snapshot. */
export function lookupModelsDevContext(model?: string): number | undefined {
  return matchCatalogModel(model)?.tokens
}

/** Advertised per-reply output limit from the shipped models.dev snapshot. */
export function lookupModelsDevOutput(model?: string): number | undefined {
  const match = matchCatalogModel(model)
  return match && isPositiveInt(outputById[match.id]) ? outputById[match.id] : undefined
}

function isPositiveInt(n: unknown): n is number {
  return typeof n === 'number' && Number.isFinite(n) && n > 0
}
