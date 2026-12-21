// Keep the existing CLI and platform targets outside Windows.
if (process.platform !== 'win32') require('electron-builder/cli')
else packageWindows().catch(error => {
  console.error(error.message)
  process.exitCode = 1
})

async function packageWindows() {
  const { prepareWindowsSigning, verifyWindowsRelease } = require('./windows-signing.cjs')
  const plan = prepareWindowsSigning()
  process.env.CSC_IDENTITY_AUTO_DISCOVERY = 'false'
  if (!plan.signed) {
    console.warn('[Windows] UNSIGNED build. SmartScreen may warn on first launch.')
    if (process.env.GITHUB_ACTIONS === 'true') process.argv.push('--publish', 'never')
    return require('electron-builder/cli')
  }
  if (process.argv.length > 2) throw new Error('Windows packaging uses the targets from electron-builder.yml. No CLI overrides are supported.')
  const builder = require('electron-builder')
  const artifacts = await builder.build({ targets: builder.Platform.WINDOWS.createTarget(), config: plan.config, publish: 'never' })
  verifyWindowsRelease(plan, artifacts)
  console.log('[Windows] Verified publisher, signatures, timestamps and updater metadata.')
}
