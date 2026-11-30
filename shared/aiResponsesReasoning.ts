import type { AiResponsesReasoning } from './types/ai'

export function normalizeResponsesReasoning(raw: unknown): AiResponsesReasoning | undefined {
  if (!raw || typeof raw !== 'object') return undefined
  const { scope, items } = raw as Partial<AiResponsesReasoning>
  if (typeof scope !== 'string' || !/^[a-f0-9]{64}$/.test(scope) || !Array.isArray(items)) return undefined
  const accepted: AiResponsesReasoning['items'] = []
  let size = 0
  for (const item of items.slice(0, 16)) {
    if (item?.type !== 'reasoning' || typeof item.id !== 'string' || !item.id || item.id.length > 128
      || typeof item.encrypted_content !== 'string' || !item.encrypted_content) continue
    size += item.encrypted_content.length
    if (size > 200_000) break
    const summary = Array.isArray(item.summary) ? item.summary.slice(0, 16).flatMap(part =>
      part?.type === 'summary_text' && typeof part.text === 'string' ? [{ type: 'summary_text' as const, text: part.text.slice(0, 4000) }] : []) : []
    accepted.push({ type: 'reasoning', id: item.id, summary, encrypted_content: item.encrypted_content })
  }
  return accepted.length ? { scope, items: accepted } : undefined
}
