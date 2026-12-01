import { beforeEach, expect, it, vi } from 'vitest'
import { CLIPBOARD_MAX_CHARS, CLIPBOARD_TOO_LARGE_ERROR } from '../../shared/clipboard'
import type { CredentialStore } from '../store/credentialStore'
import type { SettingsStore } from '../store/settingsStore'

const mocks = vi.hoisted(() => ({
  handlers: new Map<string, (event: unknown, ...args: any[]) => unknown>(),
  readText: vi.fn<() => Promise<string>>(),
  writeText: vi.fn<(text: string) => Promise<void>>(),
}))

vi.mock('electron', () => ({
  ipcMain: {
    handle: (channel: string, handler: (event: unknown, ...args: any[]) => unknown) => mocks.handlers.set(channel, handler),
    on: vi.fn(),
  },
  clipboard: { readText: mocks.readText, writeText: mocks.writeText },
}))
vi.mock('../store/appDatabase', () => ({ getAppDatabase: vi.fn(), rendererStateKey: vi.fn() }))
vi.mock('./registerSettingsHandlers', () => ({ registerSettingsHandlers: vi.fn() }))
vi.mock('./registerSnippetHandlers', () => ({ registerSnippetHandlers: vi.fn() }))
vi.mock('./registerConnectionsExportHandlers', () => ({ registerConnectionsExportHandlers: vi.fn() }))
vi.mock('./registerDownloadPathHandlers', () => ({ registerDownloadPathHandlers: vi.fn() }))

import { registerStoreHandlers } from './registerStoreHandlers'

beforeEach(() => {
  mocks.handlers.clear()
  mocks.readText.mockReset()
  mocks.writeText.mockReset()
  registerStoreHandlers(() => null, {} as CredentialStore, {} as SettingsStore)
})

it('returns the text resolved by the asynchronous Electron clipboard API', async () => {
  mocks.readText.mockResolvedValue('clipboard text')
  await expect(mocks.handlers.get('clipboard:readText')!(null)).resolves.toBe('clipboard text')
})

it('validates the resolved text against the IPC size limit', async () => {
  mocks.readText.mockResolvedValue('x'.repeat(CLIPBOARD_MAX_CHARS + 1))
  await expect(mocks.handlers.get('clipboard:readText')!(null)).rejects.toThrow(CLIPBOARD_TOO_LARGE_ERROR)
})

it('waits for the operating system clipboard write before reporting success', async () => {
  mocks.writeText.mockRejectedValue(new Error('clipboard unavailable'))
  await expect(mocks.handlers.get('clipboard:writeText')!(null, 'clipboard text')).rejects.toThrow('clipboard unavailable')
  expect(mocks.writeText).toHaveBeenCalledExactlyOnceWith('clipboard text')
})
