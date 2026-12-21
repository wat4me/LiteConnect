const fs = require('node:fs')
const path = require('node:path')
const { execFileSync } = require('node:child_process')
const { createHash } = require('node:crypto')
const yaml = require('js-yaml')

function prepareWindowsSigning(env = process.env) {
  const mode = env.WINDOWS_SIGNING_MODE?.trim().toLowerCase() || 'off'
  // Builder discovers electron-builder.yml automatically and merges these overrides once.
  const config = {}
  const azureFields = ['WINDOWS_SIGNING_ENDPOINT', 'WINDOWS_SIGNING_ACCOUNT', 'WINDOWS_SIGNING_PROFILE']
  const thumbprint = env.WINDOWS_CERT_THUMBPRINT?.trim().toUpperCase()
  const publisher = env.WINDOWS_PUBLISHER_NAME?.trim()
  if (!['off', 'store', 'azure'].includes(mode)) throw new Error('WINDOWS_SIGNING_MODE must be off, store or azure.')
  if (env.WIN_CSC_LINK || env.CSC_LINK || env.WIN_CSC_KEY_PASSWORD || env.CSC_KEY_PASSWORD) {
    throw new Error('Unexpected certificate file credentials. Use the Windows certificate store or Azure instead.')
  }
  if (mode !== 'azure' && azureFields.some(key => env[key]?.trim())) throw new Error('Azure signing settings are present outside azure mode.')
  if (mode !== 'store' && thumbprint) throw new Error('WINDOWS_CERT_THUMBPRINT requires store mode.')
  if (mode === 'off') {
    if (publisher) throw new Error('WINDOWS_PUBLISHER_NAME is configured but signing is disabled.')
    return { signed: false, config }
  }
  if (!publisher || /[\r\n]/.test(publisher)) throw new Error('Set WINDOWS_PUBLISHER_NAME to the verified certificate common name.')
  if (env.ELECTRON_BUILDER_OFFLINE === 'true') throw new Error('Signing requires an online timestamp service.')
  config.forceCodeSigning = true
  // electron-builder 25 obtains the updater publisher from signtoolOptions even on Azure.
  const signtoolOptions = { publisherName: publisher }
  config.win = { verifyUpdateCodeSignature: true, signtoolOptions }
  if (mode === 'store') {
    if (!/^[A-F0-9]{40}$/.test(thumbprint || '')) throw new Error('WINDOWS_CERT_THUMBPRINT must contain 40 hexadecimal characters.')
    Object.assign(signtoolOptions, {
      certificateSha1: thumbprint, signingHashAlgorithms: ['sha256'],
      rfc3161TimeStampServer: 'http://timestamp.digicert.com',
    })
  } else {
    const missing = [...azureFields, 'AZURE_TENANT_ID', 'AZURE_CLIENT_ID', 'AZURE_CLIENT_SECRET'].filter(key => !env[key]?.trim())
    if (missing.length) throw new Error('Missing Azure signing configuration: ' + missing.join(', '))
    // The pinned builder passes these fields as PowerShell tokens. Accept only literal service identifiers.
    const endpoint = env.WINDOWS_SIGNING_ENDPOINT.trim()
    if (!/^https:\/\/[a-z0-9-]+\.codesigning\.azure\.net\/?$/i.test(endpoint)) throw new Error('Invalid WINDOWS_SIGNING_ENDPOINT.')
    for (const key of ['WINDOWS_SIGNING_ACCOUNT', 'WINDOWS_SIGNING_PROFILE']) {
      if (!/^[a-z0-9][a-z0-9-]*$/i.test(env[key])) throw new Error('Invalid ' + key)
    }
    config.win.azureSignOptions = {
      endpoint, codeSigningAccountName: env.WINDOWS_SIGNING_ACCOUNT, certificateProfileName: env.WINDOWS_SIGNING_PROFILE,
      TimestampRfc3161: 'http://timestamp.acs.microsoft.com', TimestampDigest: 'SHA256',
    }
  }
  return { signed: true, config, thumbprint, publisher }
}

function readSignature(file) {
  const command = [
    "$ErrorActionPreference = 'Stop'",
    '[Console]::OutputEncoding = [Text.Encoding]::UTF8',
    '$sig = Get-AuthenticodeSignature -LiteralPath $env:LITECONNECT_VERIFY_FILE',
    '$cert = $sig.SignerCertificate',
    'if ($sig.Status -ne "Valid" -or $sig.SignatureType -ne "Authenticode") { throw "Invalid Authenticode signature ($($sig.Status)) on $env:LITECONNECT_VERIFY_FILE" }',
    '@{ publisher = $cert.GetNameInfo("SimpleName", $false); thumbprint = $cert.Thumbprint; timestamped = ($null -ne $sig.TimeStamperCertificate) } | ConvertTo-Json -Compress',
  ].join('\n')
  // Windows PowerShell 5 must load its own Security module, even when launched from pwsh 7.
  const shell = path.join(process.env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe')
  return JSON.parse(execFileSync(shell, ['-NoProfile', '-NonInteractive', '-Command', command], {
    windowsHide: true, encoding: 'utf8', stdio: 'pipe',
    env: { SystemRoot: process.env.SystemRoot, TEMP: process.env.TEMP, LITECONNECT_VERIFY_FILE: file },
  }).replace(/^\uFEFF/, ''))
}

function verifyWindowsRelease(plan, artifacts, read = readSignature) {
  const version = require('../package.json').version
  const name = 'LiteConnect-Setup-' + version + '.exe'
  const installers = artifacts.filter(file => file.toLowerCase().endsWith('.exe'))
  if (installers.length !== 1 || path.basename(installers[0]) !== name) throw new Error('Expected one Windows installer named ' + name)
  const installer = installers[0]
  const output = path.dirname(installer)
  const app = path.join(output, 'win-unpacked')
  for (const file of [path.join(app, 'LiteConnect.exe'), installer]) {
    const signature = read(file)
    if (!signature.timestamped || signature.publisher !== plan.publisher ||
        (plan.thumbprint && signature.thumbprint !== plan.thumbprint)) throw new Error('Unexpected publisher, certificate or missing timestamp: ' + file)
  }
  const updater = yaml.load(fs.readFileSync(path.join(app, 'resources', 'app-update.yml'), 'utf8'))
  const publishers = [updater?.publisherName].flat()
  if (publishers.length !== 1 || publishers[0] !== plan.publisher) throw new Error('Updater publisher mismatch.')
  const latest = yaml.load(fs.readFileSync(path.join(output, 'latest.yml'), 'utf8'))
  const sha512 = createHash('sha512').update(fs.readFileSync(installer)).digest('base64')
  if (latest?.version !== version || latest.path !== name || latest.sha512 !== sha512 ||
      latest.files?.length !== 1 || latest.files[0].url !== name || latest.files[0].sha512 !== sha512 ||
      latest.files[0].size !== fs.statSync(installer).size || !fs.statSync(installer + '.blockmap').size) {
    throw new Error('Windows update manifest does not match the signed installer.')
  }
}

module.exports = { prepareWindowsSigning, verifyWindowsRelease, readSignature }
