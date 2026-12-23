import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'
import http from 'node:http'
import { resolve } from 'node:path'

const ROOT = resolve(import.meta.dirname, '..')
const DEV_URL = 'http://127.0.0.1:1420'

function waitForServer(url, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs
  return new Promise((resolveReady, rejectReady) => {
    const attempt = () => {
      const req = http.get(url, (res) => {
        res.resume()
        resolveReady()
      })
      req.on('error', () => {
        if (Date.now() > deadline) {
          rejectReady(new Error(`Timed out waiting for Vite dev server at ${url}`))
        } else {
          setTimeout(attempt, 250)
        }
      })
    }
    attempt()
  })
}

async function main() {
  if (!existsSync(resolve(ROOT, 'node_modules'))) {
    console.error(
      '[tauri-dev] node_modules not found in this worktree.\n' +
      'Run `npm install` or link from the main repo first:\n' +
      '  cmd /c mklink /J D:\\project\\liteSSH-rust\\node_modules D:\\project\\liteSSH\\node_modules',
    )
    process.exit(1)
  }

  console.log('[tauri-dev] Starting Vite (Vue 3 without Electron plugin) on', DEV_URL)
  const viteBin = resolve(ROOT, 'node_modules', 'vite', 'bin', 'vite.js')
  const vite = spawn(process.execPath, [viteBin, '--config', 'vite.tauri.config.ts'], {
    cwd: ROOT,
    stdio: 'inherit',
  })

  try {
    await waitForServer(DEV_URL)
  } catch (err) {
    vite.kill()
    throw err
  }

  console.log('[tauri-dev] Vite ready. Launching Rust + Tauri v2 shell...')
  const tauri = spawn(
    'cargo',
    ['run', '--manifest-path', resolve(ROOT, 'rust', 'Cargo.toml'), '-p', 'liteconnect-tauri'],
    {
      cwd: ROOT,
      stdio: 'inherit',
      env: { ...process.env, LITECONNECT_DEV_URL: DEV_URL },
    },
  )

  const shutdown = () => {
    if (!vite.killed) vite.kill()
    if (!tauri.killed) tauri.kill()
  }
  process.on('SIGINT', shutdown)
  process.on('SIGTERM', shutdown)

  tauri.on('exit', (code) => {
    vite.kill()
    process.exit(code ?? 0)
  })
}

main().catch((err) => {
  console.error('[tauri-dev]', err)
  process.exit(1)
})
