import { execFileSync } from 'node:child_process'
import { existsSync, statSync } from 'node:fs'
import { resolve } from 'node:path'

const ROOT = resolve(import.meta.dirname, '..')
const ELECTRON_BASELINE_MB = {
  total: 507,
  main: 129,
  renderer: 203,
  gpu: 133,
  network: 42,
}

const psScript = `
$ErrorActionPreference = 'Stop'
$roots = Get-CimInstance Win32_Process -Filter "Name = 'liteconnect-tauri.exe'"
if (-not $roots) { Write-Output '[]'; exit 0 }
$all = Get-CimInstance Win32_Process
$byParent = @{}
foreach ($p in $all) {
  $ppid = [int]$p.ParentProcessId
  if (-not $byParent.ContainsKey($ppid)) { $byParent[$ppid] = @() }
  $byParent[$ppid] += $p
}
$visited = @{}
$queue = New-Object System.Collections.Generic.Queue[object]
foreach ($r in $roots) { $queue.Enqueue($r) }
$out = @()
while ($queue.Count -gt 0) {
  $cur = $queue.Dequeue()
  $pidVal = [int]$cur.ProcessId
  if ($visited.ContainsKey($pidVal)) { continue }
  $visited[$pidVal] = $true
  $out += [PSCustomObject]@{
    pid = $pidVal
    parentPid = [int]$cur.ParentProcessId
    name = $cur.Name
    workingSetBytes = [int64]$cur.WorkingSetSize
    cmd = if ($cur.CommandLine) { $cur.CommandLine } else { '' }
  }
  if ($byParent.ContainsKey($pidVal)) {
    foreach ($child in $byParent[$pidVal]) { $queue.Enqueue($child) }
  }
}
$out | ConvertTo-Json -Compress
`

function classifyRole(proc) {
  const name = (proc.name || '').toLowerCase()
  const cmd = (proc.cmd || '').toLowerCase()
  if (name === 'liteconnect-tauri.exe') return 'main'
  if (cmd.includes('--type=gpu-process')) return 'gpu'
  if (cmd.includes('--type=renderer')) return 'renderer'
  if (cmd.includes('network.mojom.networkservice')) return 'network'
  if (cmd.includes('--type=utility')) return 'utility'
  return 'webview-host'
}

const raw = execFileSync('powershell', ['-NoProfile', '-Command', psScript], { encoding: 'utf8' }).trim()
const parsed = raw ? JSON.parse(raw) : []
const list = Array.isArray(parsed) ? parsed : [parsed]

const releaseExe = resolve(ROOT, 'rust', 'target', 'release', 'liteconnect-tauri.exe')
if (existsSync(releaseExe)) {
  const mb = (statSync(releaseExe).size / (1024 * 1024)).toFixed(2)
  console.log(`\nRelease standalone .exe size: ${mb} MB`)
}

if (list.length === 0) {
  console.log('\nNo running liteconnect-tauri.exe process found.')
  console.log('Launch `npm run tauri:dev` or `rust\\target\\release\\liteconnect-tauri.exe` first, then re-run `npm run tauri:measure`.')
  process.exit(0)
}

const totals = { main: 0, renderer: 0, gpu: 0, network: 0, utility: 0, 'webview-host': 0 }
for (const p of list) {
  const role = classifyRole(p)
  totals[role] = (totals[role] || 0) + (p.workingSetBytes || 0)
}
const toMb = (bytes) => Number((bytes / (1024 * 1024)).toFixed(1))
const totalBytes = Object.values(totals).reduce((a, b) => a + b, 0)
const totalMb = toMb(totalBytes)
const deltaPct = (((totalMb - ELECTRON_BASELINE_MB.total) / ELECTRON_BASELINE_MB.total) * 100).toFixed(1)

console.log('\n=== LiteConnect Rust + Tauri v2 Live Process Memory ===')
console.table([
  { role: 'Rust Main Process', tauriMB: toMb(totals.main), electronBaselineMB: ELECTRON_BASELINE_MB.main },
  { role: 'WebView2 Renderer', tauriMB: toMb(totals.renderer), electronBaselineMB: ELECTRON_BASELINE_MB.renderer },
  { role: 'WebView2 GPU', tauriMB: toMb(totals.gpu), electronBaselineMB: ELECTRON_BASELINE_MB.gpu },
  { role: 'WebView2 Network', tauriMB: toMb(totals.network), electronBaselineMB: ELECTRON_BASELINE_MB.network },
  { role: 'WebView2 Host + Utility', tauriMB: toMb(totals['webview-host'] + totals.utility), electronBaselineMB: 0 },
  { role: 'TOTAL', tauriMB: totalMb, electronBaselineMB: ELECTRON_BASELINE_MB.total },
])
console.log(`Process count: ${list.length} | Total vs Electron baseline (507 MB): ${deltaPct}%`)
