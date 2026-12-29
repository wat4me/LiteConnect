# Clippy ratchet: fails on any clippy error, or when the number of warnings
# rises above scripts/clippy-baseline.txt. Lower the baseline when you fix warnings.
#   pwsh scripts/check-clippy.ps1            # check
#   pwsh scripts/check-clippy.ps1 -Update    # rewrite the baseline to the current count
param([switch]$Update)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
$baselineFile = Join-Path $PSScriptRoot 'clippy-baseline.txt'

$output = & cargo clippy --workspace --all-targets --locked --message-format short 2>&1 | ForEach-Object { "$_" }
$clippyExit = $LASTEXITCODE
if ($clippyExit -ne 0) {
    $output | Select-String -Pattern 'error' | ForEach-Object { Write-Host $_.Line -ForegroundColor Red }
    Write-Host "cargo clippy failed (exit $clippyExit)" -ForegroundColor Red
    exit 1
}

$warnings = $output | Where-Object { $_ -match '^\S.*:\d+:\d+: warning: ' } | ForEach-Object { $_ -replace '\\', '/' } | Sort-Object -Unique
$count = @($warnings).Count

if ($Update) {
    Set-Content -Path $baselineFile -Value $count -NoNewline
    Write-Host "clippy baseline set to $count"
    exit 0
}

$baseline = [int](Get-Content $baselineFile -Raw).Trim()
if ($count -gt $baseline) {
    Write-Host "clippy warnings increased: $count > baseline $baseline" -ForegroundColor Red
    Write-Host 'Fix the new warnings (run cargo clippy --workspace --all-targets).'
    exit 1
}
if ($count -lt $baseline) {
    Write-Host "clippy warnings dropped to $count (baseline $baseline). Run 'pwsh scripts/check-clippy.ps1 -Update' and commit the new baseline." -ForegroundColor Yellow
}
Write-Host "clippy check passed: $count warnings (baseline $baseline)"
