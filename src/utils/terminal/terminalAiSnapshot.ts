import type { IBuffer } from '@xterm/xterm'
import type { TerminalAiSnapshot } from '@/domain/terminal/types'

const MAX_RECENT_ROWS = 100
export const TERMINAL_AI_OUTPUT_MAX_CHARS = 12_000

/** Read rendered text, keeping wrapped rows together and skipping unused screen space. */
export function readTerminalAiOutput(buffer: IBuffer, selection: string): Pick<TerminalAiSnapshot, 'output' | 'source' | 'truncated'> {
  if (selection.trim()) {
    return {
      output: selection.slice(0, TERMINAL_AI_OUTPUT_MAX_CHARS).replace(/[\uD800-\uDBFF]$/, ''),
      source: 'selection',
      truncated: selection.length > TERMINAL_AI_OUTPUT_MAX_CHARS,
    }
  }

  let end = buffer.length
  const cursor = buffer.baseY + buffer.cursorY
  while (end > cursor + 1 && !buffer.getLine(end - 1)?.translateToString(true)) end--
  const start = Math.max(0, end - MAX_RECENT_ROWS)
  const rows: string[] = []
  for (let index = start; index < end; index++) {
    const line = buffer.getLine(index)
    const wrapsIntoNext = index + 1 < end && buffer.getLine(index + 1)?.isWrapped
    rows.push((line?.translateToString(!wrapsIntoNext) ?? '') + (wrapsIntoNext ? '' : '\n'))
  }
  const text = rows.join('').trimEnd().replace(/^\n+/, '')
  return {
    output: text.slice(-TERMINAL_AI_OUTPUT_MAX_CHARS).replace(/^[\uDC00-\uDFFF]/, ''),
    source: 'recent',
    truncated: start > 0 || text.length > TERMINAL_AI_OUTPUT_MAX_CHARS,
  }
}
