import { spawnSync } from 'node:child_process'
import { existsSync, statSync } from 'node:fs'
import { resolve } from 'node:path'

const ROOT = resolve(import.meta.dirname, '..')

function run(cmd, args, label) {
  console.log(`\n[tauri-build] ${label}...`)
  const res = spawnSync(cmd, args, { cwd: ROOT, stdio: 'inherit' })
  if (res.status !== 0) {
    process.exit(res.status ?? 1)
  }
}

if (!existsSync(resolve(ROOT, 'node_modules'))) {
  console.error('[tauri-build] node_modules not found. Link or install dependencies first.')
  process.exit(1)
}

const viteBin = resolve(ROOT, 'node_modules', 'vite', 'bin', 'vite.js')
run(process.execPath, [viteBin, 'build', '--config', 'vite.tauri.config.ts'], 'Building Vue 3 frontend into rust/apps/tauri-app/dist-vue')

run(
  'cargo',
  [
    'build',
    '--manifest-path',
    resolve(ROOT, 'rust', 'Cargo.toml'),
    '--release',
    '-p',
    'liteconnect-tauri',
    '--features',
    'custom-protocol',
  ],
  'Building optimized Release Rust + Tauri v2 standalone binary (LTO + strip)',
)

const exePath = resolve(ROOT, 'rust', 'target', 'release', 'liteconnect-tauri.exe')
if (existsSync(exePath)) {
  const bytes = statSync(exePath).size
  const mb = (bytes / (1024 * 1024)).toFixed(2)
  console.log('\n======================================================')
  console.log(`[tauri-build] Standalone binary ready: ${exePath}`)
  console.log(`[tauri-build] Binary size: ${mb} MB (${bytes.toLocaleString()} bytes)`)
  console.log('[tauri-build] Launch directly without Node/Vite by running the .exe above!')
  console.log('======================================================')
}
