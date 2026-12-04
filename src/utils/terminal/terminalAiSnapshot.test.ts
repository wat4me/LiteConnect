import { Terminal } from '@xterm/headless'
import { describe, expect, it } from 'vitest'
import { readTerminalAiOutput, TERMINAL_AI_OUTPUT_MAX_CHARS } from './terminalAiSnapshot'

async function withTerminal(text: string, assertOutput: (terminal: Terminal) => void) {
  const terminal = new Terminal({ allowProposedApi: true, cols: 20, rows: 12, scrollback: 200 })
  try {
    await new Promise<void>(resolve => terminal.write(text, resolve))
    assertOutput(terminal)
  } finally {
    terminal.dispose()
  }
}

describe('terminal context snapshot', () => {
  it('keeps only the most recent 100 rows and rejoins soft wraps', async () => {
    const earlier = Array.from({ length: 103 }, (_, index) => `row ${index}`).join('\r\n')
    const wrapped = '                     output'
    await withTerminal(`${earlier}\r\n${wrapped}\r\n`, terminal => {
      const result = readTerminalAiOutput(terminal.buffer.active, '')
      expect(result.source).toBe('recent')
      expect(result.truncated).toBe(true)
      expect(result.output).toMatch(/^row 6\n/)
      expect(result.output).toMatch(new RegExp(`\n${wrapped}$`))
    })
  })

  it('prefers the selection and keeps a clipped Unicode selection valid', async () => {
    await withTerminal('unselected output', terminal => {
      const selected = `${'s'.repeat(TERMINAL_AI_OUTPUT_MAX_CHARS - 1)}📄`
      expect(readTerminalAiOutput(terminal.buffer.active, selected)).toEqual({
        source: 'selection', truncated: true, output: selected.slice(0, -2),
      })
    })
  })
})
