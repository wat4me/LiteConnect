// Textarea values use LF. Map only the changed span back to the original
// text, retaining each existing separator and using the local style for new lines.
export function restoreEditorEndings(raw: string, next: string): string {
  if (!raw.includes('\r')) return next
  const previous = raw.replace(/\r\n?/g, '\n')
  if (previous === next) return raw
  let start = 0
  while (start < previous.length && previous[start] === next[start]) start++
  let tail = 0
  while (previous.length - tail > start && next.length - tail > start &&
    previous[previous.length - tail - 1] === next[next.length - tail - 1]) tail++
  const offset = (index: number) => {
    let pos = 0
    for (let i = 0; i < index; i++, pos++) {
      if (raw[pos] === '\r' && raw[pos + 1] === '\n') pos++
    }
    return pos
  }
  const left = offset(start)
  const right = offset(previous.length - tail)
  const endings = raw.slice(left, right).match(/\r\n?|\n/g) ?? []
  const lastBreak = Math.max(raw.lastIndexOf('\n', left - 1), raw.lastIndexOf('\r', left - 1))
  const prior = left && lastBreak >= 0 ? (raw[lastBreak] === '\n' && raw[lastBreak - 1] === '\r' ? '\r\n' : raw[lastBreak]) : undefined
  const fallback = prior ?? raw.slice(right).match(/\r\n?|\n/)?.[0] ?? raw.match(/\r\n?|\n/)?.[0] ?? '\n'
  let i = 0
  const middle = next.slice(start, next.length - tail).replace(/\n/g, () => endings[i++] ?? fallback)
  return raw.slice(0, left) + middle + raw.slice(right)
}
