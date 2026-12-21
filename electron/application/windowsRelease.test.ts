import { describe, expect, it } from 'vitest'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { createHash } from 'node:crypto'
import { createRequire } from 'node:module'

const require = createRequire(import.meta.url)
const { prepareWindowsSigning, verifyWindowsRelease } = require('../../scripts/windows-signing.cjs')
const version = require('../../package.json').version
const publisher = 'Example Developer'
const thumbprint = 'A1'.repeat(20)
const store = { WINDOWS_SIGNING_MODE: 'store', WINDOWS_CERT_THUMBPRINT: thumbprint, WINDOWS_PUBLISHER_NAME: publisher }
const azure = {
  WINDOWS_SIGNING_MODE: 'azure', WINDOWS_PUBLISHER_NAME: publisher,
  WINDOWS_SIGNING_ENDPOINT: 'https://eus.codesigning.azure.net/', WINDOWS_SIGNING_ACCOUNT: 'example',
  WINDOWS_SIGNING_PROFILE: 'public-trust', AZURE_TENANT_ID: 'tenant', AZURE_CLIENT_ID: 'client', AZURE_CLIENT_SECRET: 'fixture-secret',
}

describe('Windows release signing', () => {
  it('requires explicit credentials and never silently downgrades a configured release', () => {
    expect(prepareWindowsSigning({}).signed).toBe(false)
    expect(() => prepareWindowsSigning({ WINDOWS_SIGNING_MODE: 'azur' })).toThrow('WINDOWS_SIGNING_MODE')
    expect(() => prepareWindowsSigning({ WINDOWS_PUBLISHER_NAME: publisher })).toThrow('disabled')
    expect(() => prepareWindowsSigning({ ...store, WINDOWS_CERT_THUMBPRINT: 'bad' })).toThrow('THUMBPRINT')
    expect(() => prepareWindowsSigning({ ...azure, AZURE_CLIENT_SECRET: '' })).toThrow('AZURE_CLIENT_SECRET')
    expect(() => prepareWindowsSigning({ ...azure, WINDOWS_SIGNING_ENDPOINT: 'https://example.org/' })).toThrow('ENDPOINT')
    expect(() => prepareWindowsSigning({ ...azure, WINDOWS_SIGNING_PROFILE: 'name;other' })).toThrow('PROFILE')
    expect(() => prepareWindowsSigning({ ...azure, WIN_CSC_LINK: 'unexpected' })).toThrow('certificate file')
    expect(() => prepareWindowsSigning({ ...store, ELECTRON_BUILDER_OFFLINE: 'true' })).toThrow('timestamp')
  })

  it.each([azure, store])('validates $WINDOWS_SIGNING_MODE against the installed builder schema', async env => {
    const { getConfig, validateConfiguration } = require('app-builder-lib/out/util/config/config')
    const { DebugLogger } = require('builder-util')
    const plan = prepareWindowsSigning(env)
    expect(JSON.stringify(plan)).not.toContain('fixture-secret')
    const merged = await getConfig(process.cwd(), null, plan.config)
    await expect(validateConfiguration(merged, new DebugLogger(false))).resolves.toBeUndefined()
    expect(merged.forceCodeSigning).toBe(true)
    expect(merged.win).toMatchObject({
      verifyUpdateCodeSignature: true, signtoolOptions: { publisherName: publisher },
      target: [{ target: 'nsis', arch: ['x64'] }],
    })
    if (env.WINDOWS_SIGNING_MODE === 'store') {
      expect(merged.win.signtoolOptions).toMatchObject({ certificateSha1: thumbprint, signingHashAlgorithms: ['sha256'] })
    } else {
      expect(merged.win.azureSignOptions).toMatchObject({ TimestampDigest: 'SHA256', certificateProfileName: 'public-trust' })
    }
  })

  it('requires both binaries, the expected identity, timestamps and matching updater data', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'liteconnect-win-verify-'))
    const plan = prepareWindowsSigning(store)
    const name = 'LiteConnect-Setup-' + version + '.exe'
    const installer = path.join(dir, name)
    const app = path.join(dir, 'win-unpacked', 'LiteConnect.exe')
    const resources = path.join(dir, 'win-unpacked', 'resources')
    const signature = { publisher, thumbprint, timestamped: true }
    const sha512 = createHash('sha512').update('test').digest('base64')
    try {
      fs.mkdirSync(resources, { recursive: true })
      fs.writeFileSync(installer, 'test')
      fs.writeFileSync(installer + '.blockmap', 'blockmap')
      fs.writeFileSync(path.join(dir, 'latest.yml'), JSON.stringify({ version, path: name, sha512, files: [{ url: name, sha512, size: 4 }] }))
      const updater = path.join(resources, 'app-update.yml')
      fs.writeFileSync(updater, JSON.stringify({ publisherName: [publisher] }))
      const checked: string[] = []
      verifyWindowsRelease(plan, [installer], (file: string) => { checked.push(file); return signature })
      expect(checked).toEqual([app, installer])
      expect(() => verifyWindowsRelease(plan, [], () => signature)).toThrow('installer')
      for (const invalid of [{ publisher: 'Different' }, { timestamped: false }, { thumbprint: 'Other' }]) {
        expect(() => verifyWindowsRelease(plan, [installer], (file: string) =>
          file === installer ? { ...signature, ...invalid } : signature)).toThrow('Unexpected publisher')
      }
      fs.appendFileSync(installer, 'changed')
      expect(() => verifyWindowsRelease(plan, [installer], () => signature)).toThrow('manifest')
      fs.writeFileSync(updater, 'publisherName: [Other]')
      expect(() => verifyWindowsRelease(plan, [installer], () => signature)).toThrow('Updater publisher')
    } finally {
      fs.rmSync(dir, { recursive: true, force: true })
    }
  })
})
