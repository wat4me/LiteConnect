import { describe, expect, it, vi } from 'vitest'
import { EncryptionUnavailableError } from '../utils/secretCrypto'

const safeStorageState = vi.hoisted(() => ({ available: true }))
vi.mock('electron', () => ({
  safeStorage: {
    isAsyncEncryptionAvailable: async () => safeStorageState.available,
    encryptStringAsync: async (value: string) => Buffer.from(`sealed:${value}`),
    decryptStringAsync: async (value: Buffer) => {
      const text = value.toString()
      if (!safeStorageState.available || !text.startsWith('sealed:')) throw new Error('bad ciphertext')
      return { result: text.slice('sealed:'.length), shouldReEncrypt: false }
    },
  },
}))

import { decryptStoredSecret, decryptStoredSecretOrEmpty, encryptStoredSecret } from './storedSecrets'

describe('stored secrets', () => {
  it('round trips a stored API key and handles corrupt ciphertext without exposing it', async () => {
    safeStorageState.available = true
    const ciphertext = await encryptStoredSecret('secret')
    expect(ciphertext).not.toContain('secret')
    await expect(decryptStoredSecret(ciphertext)).resolves.toBe('secret')
    await expect(decryptStoredSecretOrEmpty('not-ciphertext')).resolves.toBe('')
  })

  it('refuses plaintext saves and does not expose saved ciphertext when the key store is unavailable', async () => {
    safeStorageState.available = false
    await expect(encryptStoredSecret('secret')).rejects.toThrow(EncryptionUnavailableError)
    await expect(encryptStoredSecret('')).resolves.toBe('')
    await expect(decryptStoredSecret(Buffer.from('sealed:old-key').toString('base64'))).rejects.toHaveProperty('name', 'DecryptionError')
    await expect(decryptStoredSecretOrEmpty(Buffer.from('sealed:old-key').toString('base64'))).resolves.toBe('')
    safeStorageState.available = true
  })
})
