import { beforeEach, expect, it, vi } from 'vitest'
const mocks = vi.hoisted(() => ({ values: { credentialAutoFillEnabled: true, theme: 'light', dbOpenMode: 'newWindow' }, save: vi.fn() }))
vi.mock('electron', () => ({ app: { getPath: () => '/unused' }, safeStorage: { isAsyncEncryptionAvailable: async () => false } }))
vi.mock('./appDatabase', () => ({ SINGLETONS: { settings: 'settings' }, getAppDatabase: () => ({ getSingleton: () => structuredClone(mocks.values), setSingleton: mocks.save }) }))
import { SettingsStore } from './settingsStore'
beforeEach(() => vi.clearAllMocks())

it('removes only the obsolete autofill preference and migrates once', async () => {
  const store = new SettingsStore()
  await store.initMigrations()
  expect(mocks.save).toHaveBeenCalledExactlyOnceWith('settings', { theme: 'light', dbOpenMode: 'newWindow' })
  expect(store.getTheme()).toBe('light')
  expect(store.getDbOpenMode()).toBe('newWindow')
  await store.initMigrations()
  expect(mocks.save).toHaveBeenCalledOnce()
})

it('keeps the previous in-memory settings when SQLite commit fails', async () => {
  const store = new SettingsStore()
  await store.init()
  mocks.save.mockImplementationOnce(() => { throw new Error('disk full') })
  await expect(store.applyMany({ theme: 'dark', appBackground: { fileName: 'wallpaper-0123456789abcdef0123456789abcdef.png' } })).rejects.toThrow('disk full')
  expect(store.getTheme()).toBe('light')
  expect(store.getAppBackground().fileName).toBe('')
  await store.applyMany({ theme: 'dark' })
  expect(store.getTheme()).toBe('dark')
})

it('defaults both UI sizes and persists each selection independently', async () => {
  const store = new SettingsStore()
  await store.init()
  expect(store.getAll()).toMatchObject({ uiDensity: 'standard', uiFontSize: 'standard' })
  await expect(store.applyMany({ uiFontSize: 'comfortable' })).resolves.toMatchObject({ uiDensity: 'standard', uiFontSize: 'comfortable' })
  await expect(store.applyMany({ uiDensity: 'compact' })).resolves.toMatchObject({ uiDensity: 'compact', uiFontSize: 'comfortable' })
  expect(mocks.save).toHaveBeenLastCalledWith('settings', expect.objectContaining({ uiDensity: 'compact', uiFontSize: 'comfortable' }))
})

it('defaults title bar tools to hidden and persists visibility independently', async () => {
  const store = new SettingsStore()
  await store.init()
  expect(store.getAll()).toMatchObject({ titlebarResourcesVisible: false, titlebarShortcutsVisible: false })
  await expect(store.applyMany({ titlebarResourcesVisible: true })).resolves.toMatchObject({ titlebarResourcesVisible: true, titlebarShortcutsVisible: false })
  await expect(store.applyMany({ titlebarShortcutsVisible: true })).resolves.toMatchObject({ titlebarResourcesVisible: true, titlebarShortcutsVisible: true })
  await expect(store.applyMany({ titlebarResourcesVisible: false })).resolves.toMatchObject({ titlebarResourcesVisible: false, titlebarShortcutsVisible: true })
  expect(mocks.save).toHaveBeenLastCalledWith('settings', expect.objectContaining({ titlebarResourcesVisible: false, titlebarShortcutsVisible: true }))
})
