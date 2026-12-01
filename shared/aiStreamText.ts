import type { AiHistoryRecord, AiStreamTextLengths } from './types/ai'

/** Remove a failed attempt's suffix while keeping earlier text and tool cards. */
export function discardAiStreamText(
  message: Pick<AiHistoryRecord, 'content' | 'reasoningContent' | 'segments'>,
  discard: AiStreamTextLengths,
): void {
  if (discard.content) message.content = message.content.slice(0, -discard.content)
  if (discard.reasoning) message.reasoningContent = message.reasoningContent?.slice(0, -discard.reasoning) || undefined
  const remaining = { ...discard }
  const segments = message.segments ?? []
  for (let i = segments.length - 1; i >= 0 && (remaining.content || remaining.reasoning); i--) {
    const segment = segments[i]
    if (segment.kind === 'tool' || !remaining[segment.kind]) continue
    const length = Math.min(segment.text.length, remaining[segment.kind])
    remaining[segment.kind] -= length
    if (length === segment.text.length) segments.splice(i, 1)
    else segment.text = segment.text.slice(0, segment.text.length - length)
  }
}
