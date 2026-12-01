import { safeStorage } from 'electron'
import { DecryptionError } from '../utils/validation'
import { sealSecret } from '../utils/secretCrypto'
import { t } from '../i18n'

export function secretEncryptionAvailable(): Promise<boolean> {
  return safeStorage.isAsyncEncryptionAvailable()
}

export async function encryptStoredSecret(value: string): Promise<string> {
  return (await sealSecret(value, {
    available: secretEncryptionAvailable,
    encrypt: async (plain) => (await safeStorage.encryptStringAsync(plain)).toString('base64'),
    unavailableMessage: t('crypto.encryptionUnavailable'),
  })).value
}

export async function decryptStoredSecret(value: string, messageKey = 'crypto.apiKeyDecryptFailed', field: 'password' | 'privateKey' | 'apiKey' = 'apiKey'): Promise<string> {
  if (!value) return value
  try {
    const ciphertext = Buffer.from(value, 'base64')
    const decoded = await safeStorage.decryptStringAsync(ciphertext)
    return decoded.shouldReEncrypt ? (await safeStorage.decryptStringAsync(ciphertext)).result : decoded.result
  } catch {
    throw new DecryptionError(t(messageKey), field)
  }
}

export async function decryptStoredSecretOrEmpty(value: string, messageKey?: string, field?: 'password' | 'privateKey' | 'apiKey'): Promise<string> {
  try {
    return await decryptStoredSecret(value, messageKey, field)
  } catch {
    return ''
  }
}
