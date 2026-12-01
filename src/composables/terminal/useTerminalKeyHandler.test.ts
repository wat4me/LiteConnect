import { describe, expect, it, vi } from 'vitest'
import { ElMessage } from 'element-plus/es/components/message/index'
import { resetPageScrollHintForTests, useTerminalKeyHandler } from './useTerminalKeyHandler'

vi.mock('element-plus/es/components/message/index', () => ({ ElMessage: { error: vi.fn() } }))
vi.mock('@/i18n', () => ({ t: (key: string) => key }))

function makeHandler() {
  const setFontSize = vi.fn()
  const toggleSearch = vi.fn()
  const pasteFromClipboard = vi.fn(async () => {})
  let fontSize = 14
  const { handleKey } = useTerminalKeyHandler({
    getTerminal: () => null,
    getFontSize: () => fontSize,
    setFontSize: (size) => {
      fontSize = size
      setFontSize(size)
    },
    toggleSearch,
    pasteFromClipboard,
  })
  return { handleKey, setFontSize, toggleSearch, pasteFromClipboard, getFontSize: () => fontSize }
}

function keydown(init: {
  key: string
  code?: string
  ctrlKey?: boolean
  metaKey?: boolean
  altKey?: boolean
  shiftKey?: boolean
}): KeyboardEvent {
  return {
    type: 'keydown',
    key: init.key,
    code: init.code ?? '',
    ctrlKey: init.ctrlKey ?? false,
    metaKey: init.metaKey ?? false,
    altKey: init.altKey ?? false,
    shiftKey: init.shiftKey ?? false,
    preventDefault() {},
    stopPropagation() {},
  } as KeyboardEvent
}

describe('useTerminalKeyHandler font zoom', () => {
  it('Ctrl+= and Ctrl++ both enlarge font', () => {
    const h = makeHandler()
    expect(h.handleKey(keydown({ key: '=', code: 'Equal', ctrlKey: true }))).toBe(false)
    expect(h.setFontSize).toHaveBeenCalledWith(15)
    expect(h.handleKey(keydown({ key: '+', code: 'Equal', ctrlKey: true, shiftKey: true }))).toBe(false)
    expect(h.setFontSize).toHaveBeenLastCalledWith(16)
  })

  it('Ctrl+- shrinks font and stops at 10', () => {
    const h = makeHandler()
    h.handleKey(keydown({ key: '-', code: 'Minus', ctrlKey: true }))
    expect(h.setFontSize).toHaveBeenCalledWith(13)
    const tiny = makeHandler()
    tiny.handleKey(keydown({ key: '-', code: 'Minus', ctrlKey: true }))
    // drive down to min
    for (let i = 0; i < 20; i++) {
      tiny.handleKey(keydown({ key: '-', code: 'Minus', ctrlKey: true }))
    }
    expect(tiny.getFontSize()).toBe(10)
  })

  it('tips once for bare PageUp and PageDown on the normal buffer', () => {
    resetPageScrollHintForTests()
    const onBarePageKey = vi.fn()
    const { handleKey } = useTerminalKeyHandler({
      getTerminal: () => ({ buffer: { active: { type: 'normal' } } }) as never,
      getFontSize: () => 14,
      setFontSize: vi.fn(),
      toggleSearch: vi.fn(),
      pasteFromClipboard: vi.fn(async () => {}),
      onBarePageKey,
    })
    expect(handleKey(keydown({ key: 'PageDown' }))).toBe(true)
    expect(handleKey(keydown({ key: 'PageUp' }))).toBe(true)
    expect(handleKey(keydown({ key: 'PageDown', shiftKey: true }))).toBe(true)
    expect(onBarePageKey).toHaveBeenCalledTimes(1)
  })

  it('does not tip inside a full-screen program or while the key repeats', () => {
    resetPageScrollHintForTests()
    const onBarePageKey = vi.fn()
    const base = {
      getFontSize: () => 14,
      setFontSize: vi.fn(),
      toggleSearch: vi.fn(),
      pasteFromClipboard: vi.fn(async () => {}),
      onBarePageKey,
    }
    const alternate = useTerminalKeyHandler({
      ...base,
      getTerminal: () => ({ buffer: { active: { type: 'alternate' } } }) as never,
    })
    alternate.handleKey(keydown({ key: 'PageDown' }))
    const repeating = useTerminalKeyHandler({
      ...base,
      getTerminal: () => ({ buffer: { active: { type: 'normal' } } }) as never,
    })
    repeating.handleKey({ ...keydown({ key: 'PageDown' }), repeat: true } as KeyboardEvent)
    expect(onBarePageKey).not.toHaveBeenCalled()
  })

  it('does not grow past 24', () => {
    const setFontSize = vi.fn()
    const { handleKey } = useTerminalKeyHandler({
      getTerminal: () => null,
      getFontSize: () => 24,
      setFontSize,
      toggleSearch: vi.fn(),
      pasteFromClipboard: vi.fn(async () => {}),
    })
    handleKey(keydown({ key: '=', code: 'Equal', ctrlKey: true }))
    expect(setFontSize).not.toHaveBeenCalled()
  })
})

describe('useTerminalKeyHandler clipboard and search shortcuts', () => {
  it('reports a rejected clipboard write from the copy shortcut', async () => {
    const clipboardWriteText = vi.fn().mockRejectedValue(new Error('clipboard unavailable'))
    vi.stubGlobal('window', { LiteConnect: { clipboardWriteText } })
    try {
      const { handleKey } = useTerminalKeyHandler({
        getTerminal: () => ({ hasSelection: () => true, getSelection: () => 'selected text' }) as never,
        getFontSize: () => 14,
        setFontSize: vi.fn(),
        toggleSearch: vi.fn(),
        pasteFromClipboard: vi.fn(),
      })
      expect(handleKey(keydown({ key: 'c', ctrlKey: true }))).toBe(false)
      expect(clipboardWriteText).toHaveBeenCalledExactlyOnceWith('selected text')
      await vi.waitFor(() => expect(ElMessage.error).toHaveBeenCalledExactlyOnceWith('common.copyFailed'))
    } finally {
      vi.unstubAllGlobals()
    }
  })

  it('pastes on Ctrl+V, Ctrl+Shift+V, CapsLock Ctrl+V, and IME Process+KeyV', () => {
    const h = makeHandler()
    expect(h.handleKey(keydown({ key: 'v', code: 'KeyV', ctrlKey: true }))).toBe(false)
    expect(h.handleKey(keydown({ key: 'V', code: 'KeyV', ctrlKey: true, shiftKey: true }))).toBe(false)
    expect(h.handleKey(keydown({ key: 'V', code: 'KeyV', ctrlKey: true }))).toBe(false)
    expect(h.handleKey(keydown({ key: 'Process', code: 'KeyV', ctrlKey: true }))).toBe(false)
    expect(h.handleKey(keydown({ key: 'v', code: 'KeyV', metaKey: true }))).toBe(false)
    expect(h.pasteFromClipboard).toHaveBeenCalledTimes(5)
  })

  it('ignores Ctrl+Alt+V (AltGr) for paste', () => {
    const h = makeHandler()
    expect(h.handleKey(keydown({ key: 'v', code: 'KeyV', ctrlKey: true, altKey: true }))).toBe(true)
    expect(h.pasteFromClipboard).not.toHaveBeenCalled()
  })

  it('handles Ctrl+Shift+C without sending SIGINT and passes bare Ctrl+C through without selection', () => {
    const h = makeHandler()
    expect(h.handleKey(keydown({ key: 'C', code: 'KeyC', ctrlKey: true, shiftKey: true }))).toBe(false)
    expect(h.handleKey(keydown({ key: 'c', code: 'KeyC', ctrlKey: true }))).toBe(true)
  })

  it('opens search on Ctrl+F including with CapsLock or IME', () => {
    const h = makeHandler()
    expect(h.handleKey(keydown({ key: 'f', code: 'KeyF', ctrlKey: true }))).toBe(false)
    expect(h.handleKey(keydown({ key: 'F', code: 'KeyF', ctrlKey: true }))).toBe(false)
    expect(h.handleKey(keydown({ key: 'Process', code: 'KeyF', ctrlKey: true }))).toBe(false)
    expect(h.toggleSearch).toHaveBeenCalledTimes(3)
  })
})
