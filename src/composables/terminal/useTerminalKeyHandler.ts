import type { Terminal } from '@xterm/xterm'
import { copyTextWithFeedback } from '@/utils/shared/clipboard'
import {
  isTerminalFontZoomInKey,
  isTerminalFontZoomOutKey,
  stepTerminalFontSize,
} from '@/utils/terminal/terminalFontZoom'

export function useTerminalKeyHandler(deps: {
  getTerminal: () => Terminal | null
  getFontSize: () => number
  setFontSize: (size: number) => void
  toggleSearch: () => void
  /** Shared clipboard read, limit feedback and paste confirmation. */
  pasteFromClipboard: () => Promise<void>
  /** Bare PageUp/PageDown on the normal buffer. Fired once per app run. */
  onBarePageKey?: () => void
}) {
  function handleKey(event: KeyboardEvent): boolean {
    if (event.type !== 'keydown') return true
    const terminal = deps.getTerminal()
    const ctrlOrCmd = event.ctrlKey || event.metaKey

    if (isTerminalFontZoomInKey(event)) {
      event.preventDefault()
      const next = stepTerminalFontSize(deps.getFontSize(), 1)
      if (next !== deps.getFontSize()) deps.setFontSize(next)
      return false
    }

    if (isTerminalFontZoomOutKey(event)) {
      event.preventDefault()
      const next = stepTerminalFontSize(deps.getFontSize(), -1)
      if (next !== deps.getFontSize()) deps.setFontSize(next)
      return false
    }

    if (ctrlOrCmd && !event.altKey && !event.shiftKey && isLetterKey(event, 'f', 'KeyF')) {
      event.preventDefault()
      deps.toggleSearch()
      return false
    }

    if (ctrlOrCmd && !event.altKey && isLetterKey(event, 'v', 'KeyV')) {
      event.preventDefault()
      event.stopPropagation()
      void deps.pasteFromClipboard()
      return false
    }

    if (event.ctrlKey && !event.metaKey && !event.altKey && isLetterKey(event, 'c', 'KeyC')) {
      if (event.shiftKey) {
        event.preventDefault()
        event.stopPropagation()
        if (terminal && terminal.hasSelection()) {
          void copyTextWithFeedback(terminal.getSelection())
        }
        return false
      }
      if (terminal && terminal.hasSelection()) {
        event.preventDefault()
        void copyTextWithFeedback(terminal.getSelection())
        return false
      }
      return true
    }

    if (event.metaKey && !event.ctrlKey && !event.altKey && isLetterKey(event, 'c', 'KeyC')) {
      if (terminal && terminal.hasSelection()) {
        event.preventDefault()
        void copyTextWithFeedback(terminal.getSelection())
      }
      return false
    }

    if (isBarePageKey(event) && !isAlternateScreen(terminal) && takePageScrollHint()) {
      deps.onBarePageKey?.()
    }

    return true
  }

  return { handleKey }
}

let pageScrollHintTaken = false

export function resetPageScrollHintForTests(): void {
  pageScrollHintTaken = false
}

function takePageScrollHint(): boolean {
  if (pageScrollHintTaken) return false
  pageScrollHintTaken = true
  return true
}

function isBarePageKey(event: KeyboardEvent): boolean {
  if (event.repeat) return false
  if (event.shiftKey || event.altKey || event.ctrlKey || event.metaKey) return false
  return event.key === 'PageUp' || event.key === 'PageDown'
}

function isLetterKey(event: KeyboardEvent, lower: string, code: string): boolean {
  return event.key.toLowerCase() === lower || (event.key === 'Process' && event.code === code)
}

function isAlternateScreen(terminal: Terminal | null): boolean {
  return terminal?.buffer.active.type === 'alternate'
}
