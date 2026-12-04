import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/i18n', () => ({ t: (key: string) => key }))

let variables: Map<string, string>
let attributes: Map<string, string>
let storage: Map<string, string>
let updateTitleBar: ReturnType<typeof vi.fn>

beforeEach(() => {
  vi.resetModules()
  variables = new Map()
  attributes = new Map()
  storage = new Map()
  updateTitleBar = vi.fn()
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
  })
  vi.stubGlobal('document', { createElement: () => ({}), documentElement: {
    setAttribute: (key: string, value: string) => attributes.set(key, value),
    style: {
      setProperty: (key: string, value: string) => variables.set(key, value),
      removeProperty: (key: string) => variables.delete(key),
    },
  } })
  vi.stubGlobal('window', { LiteConnect: { updateTitleBar } })
})

afterEach(() => vi.unstubAllGlobals())

describe('theme highlights and preset compatibility', () => {
  it.each([
    { theme: 'light', palette: 'auto', expected: 4.5 },
    { theme: 'eyecare', palette: 'auto', expected: 4.5 },
    { theme: 'dark', palette: 'auto', expected: 1 },
    { theme: 'dark', palette: 'light', expected: 4.5 },
    { theme: 'light', palette: 'dark', expected: 1 },
    { theme: 'dark', palette: 'solarized-light', expected: 4.5 },
    { theme: 'solarized-light', palette: 'auto', expected: 4.5 },
    { theme: 'nord', palette: 'auto', expected: 1 },
    { theme: 'catppuccin-mocha', palette: 'auto', expected: 1 },
    { theme: 'mist-blue', palette: 'auto', expected: 4.5 },
    { theme: 'pine', palette: 'auto', expected: 1 },
    { theme: 'dusk-plum', palette: 'auto', expected: 1 },
  ] as const)('uses the actual terminal palette for contrast protection: $theme / $palette', async ({ theme, palette, expected }) => {
    const { getTerminalMinimumContrastRatio } = await import('./useTheme')
    expect(getTerminalMinimumContrastRatio(theme, undefined, palette)).toBe(expected)
  })

  it('updates contrast protection when a custom terminal background changes brightness', async () => {
    const { getTerminalMinimumContrastRatio } = await import('./useTheme')
    expect(getTerminalMinimumContrastRatio('custom', { bgColor: '#ffffff', fontColor: '#222222' })).toBe(4.5)
    expect(getTerminalMinimumContrastRatio('custom', { bgColor: '#15101b', fontColor: '#ffffff' })).toBe(1)
  })

  it.each([
    { bgColor: '#15101b', fontColor: '#f2e9ff', accentStrength: 10, selectionStrength: 30 },
    { bgColor: '#fff4dc', fontColor: '#372a16', accentStrength: 8, selectionStrength: 20 },
    { bgColor: '#163b2e', fontColor: '#e3ffee', accentStrength: 10, selectionStrength: 30 },
  ])('links highlights to the active accent on custom background $bgColor', async colors => {
    const { useTheme, getTerminalColors } = await import('./useTheme')
    const theme = useTheme()
    theme.setCustomColors({ fontColor: colors.fontColor, bgColor: colors.bgColor })
    theme.setTheme('custom')
    expect(variables.get('--bg-primary')).toBe(colors.bgColor)
    expect(variables.get('--text-primary')).toBe(colors.fontColor)
    expect(variables.get('--accent-bg')).toBe(`color-mix(in srgb, var(--accent) ${colors.accentStrength}%, transparent)`)
    expect(variables.get('--selection-bg')).toBe(`color-mix(in srgb, var(--accent) ${colors.selectionStrength}%, transparent)`)
    // A runtime accent override remains authoritative: derived values retain the
    // reference instead of an RGB snapshot captured when the theme was applied.
    variables.set('--accent', '#cb42a4')
    expect(variables.get('--accent-bg')).toContain('var(--accent)')
    expect(variables.get('--selection-bg')).toContain('var(--accent)')
    expect(getTerminalColors('custom', theme.customColors.value)).toMatchObject({
      background: colors.bgColor, foreground: colors.fontColor,
    })
    // The titlebar paints with the chrome surface, so the native overlay matches it.
    expect(updateTitleBar).toHaveBeenLastCalledWith('custom', expect.objectContaining({ color: variables.get('--bg-secondary') }))
  })

  it.each(['dark', 'light', 'eyecare'] as const)('clears all custom inline tokens before switching to %s', async preset => {
    const { useTheme } = await import('./useTheme')
    const theme = useTheme()
    const colors = { fontColor: '#362020', bgColor: '#fff0e1' }
    theme.setCustomColors(colors)
    theme.setTheme('custom')
    expect(variables.size).toBeGreaterThan(0)
    theme.setTheme(preset)
    expect(variables.size).toBe(0)
    expect(attributes.get('data-theme')).toBe(preset)
    expect(storage.get('liteconnect-theme')).toBe(preset)
    expect(updateTitleBar).toHaveBeenLastCalledWith(preset)
    theme.setTheme('custom')
    expect(theme.customColors.value).toEqual(colors)
    expect(variables.get('--bg-primary')).toBe(colors.bgColor)
    expect(variables.get('--accent-bg')).toContain('var(--accent)')
  })

  it('recalculates highlight strengths when custom colors cross dark and light modes', async () => {
    const { useTheme } = await import('./useTheme')
    const theme = useTheme()
    theme.setTheme('custom')
    expect(variables.get('--selection-bg')).toContain('30%')
    expect(variables.get('--small-text-adjustment')).toBe('1px')
    theme.setCustomColors({ fontColor: '#222222', bgColor: '#ffffff' })
    expect(variables.get('--selection-bg')).toContain('20%')
    expect(variables.get('--accent-bg')).toContain('8%')
    expect(variables.get('--small-text-adjustment')).toBe('0px')
    expect(variables.get('--text-primary')).toBe('#222222')
    expect(JSON.parse(storage.get('liteconnect-custom-colors')!)).toEqual(theme.customColors.value)
  })

  it.each([
    ['nord', '#2e3440'], ['catppuccin-mocha', '#1e1e2e'], ['solarized-light', '#fdf6e3'],
    ['mist-blue', '#f7faff'], ['pine', '#181f1c'], ['dusk-plum', '#241e2c'],
  ] as const)('restores %s at startup and uses its colors for automatic and manual terminal palettes', async (id, background) => {
    storage.set('liteconnect-theme', id)
    const { useTheme, getTerminalColors } = await import('./useTheme')
    expect(useTheme().theme.value).toBe(id)
    expect(attributes.get('data-theme')).toBe(id)
    expect(updateTitleBar).toHaveBeenLastCalledWith(id)
    expect(getTerminalColors(id).background).toBe(background)
    expect(getTerminalColors('dark', undefined, id)).toEqual(getTerminalColors(id))
  })

  it.each([
    ['dark', '#242220', '#f3eee7', '#dea17b'],
    ['light', '#fcfdfd', '#1c2b30', '#116970'],
    ['eyecare', '#f7f3e8', '#42392d', '#476346'],
    ['mist-blue', '#f7faff', '#1c2b4a', '#3158a6'],
    ['pine', '#181f1c', '#e6f0e8', '#79c69a'],
    ['dusk-plum', '#241e2c', '#f3e9f2', '#e5a6cb'],
  ] as const)('matches the %s interface colors in the automatic terminal palette', async (theme, background, foreground, cursor) => {
    const { getTerminalColors } = await import('./useTheme')
    expect(getTerminalColors(theme)).toMatchObject({ background, foreground, cursor })
  })

  it('restores persisted custom colors and live accent-derived highlights at startup', async () => {
    storage.set('liteconnect-theme', 'custom')
    storage.set('liteconnect-custom-colors', JSON.stringify({ fontColor: '#efe9fc', bgColor: '#241633' }))
    const { useTheme } = await import('./useTheme')
    expect(useTheme().theme.value).toBe('custom')
    expect(variables.get('--bg-primary')).toBe('#241633')
    expect(variables.get('--accent-bg')).toContain('var(--accent)')
    expect(variables.get('--selection-bg')).toContain('var(--accent)')
  })
})
