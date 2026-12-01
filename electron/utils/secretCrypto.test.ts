import { describe, expect, it } from 'vitest'
import { EncryptionUnavailableError, sealSecret } from './secretCrypto'

describe('sealSecret', () => {
  it('keeps empty values unencrypted', async () => {
    await expect(
      sealSecret('', {
        available: async () => false,
        encrypt: async () => 'nope',
        unavailableMessage: 'no enc',
      }),
    ).resolves.toEqual({ value: '', encrypted: false })
  })

  it('encrypts when available', async () => {
    await expect(
      sealSecret('secret', {
        available: async () => true,
        encrypt: async (v) => `enc:${v}`,
        unavailableMessage: 'no enc',
      }),
    ).resolves.toEqual({ value: 'enc:secret', encrypted: true })
  })

  it('refuses plaintext when encryption is unavailable', async () => {
    await expect(
      sealSecret('secret', {
        available: async () => false,
        encrypt: async (v) => v,
        unavailableMessage: 'no enc',
      }),
    ).rejects.toThrow(EncryptionUnavailableError)
  })
})
