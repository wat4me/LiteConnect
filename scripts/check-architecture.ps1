# Enforces the crate layering described in ARCHITECTURE.md.
# Run from anywhere: pwsh scripts/check-architecture.ps1
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

# Allowed workspace-internal dependencies per crate (normal, dev and build deps).
$allowed = @{
    'lc-protocol'      = @()
    'lc-store'         = @('lc-protocol')
    'lc-ssh'           = @('lc-protocol')
    # Docker over SSH, DB SSH tunnel and MCP tools all ride on lc-ssh sessions.
    'lc-docker'        = @('lc-protocol', 'lc-ssh')
    'lc-db'            = @('lc-protocol', 'lc-ssh')
    'lc-ai'            = @('lc-protocol')
    'lc-mcp'           = @('lc-protocol', 'lc-ssh')
    'lc-dnd'           = @('lc-protocol')
    'lc-ui'            = @('lc-protocol')
    'lc-backend'       = @('lc-protocol', 'lc-store', 'lc-ssh', 'lc-docker', 'lc-db', 'lc-ai', 'lc-mcp', 'lc-dnd')
    'liteconnect-gpui' = @('*')
}

# Known violations being removed. Each entry must name the plan that removes it;
# delete the entry together with the violation.
$exceptions = @{}

# Only these crates may depend on the GPUI framework.
$guiCrates = @('lc-ui', 'liteconnect-gpui')
$guiDeps = @('gpui', 'gpui_platform')

$meta = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
$members = @{}
foreach ($p in $meta.packages) { $members[$p.name] = $p }

$errors = [System.Collections.Generic.List[string]]::new()
$usedExceptions = [System.Collections.Generic.HashSet[string]]::new()

foreach ($p in $meta.packages) {
    if (-not $allowed.ContainsKey($p.name)) {
        $errors.Add("$($p.name): new workspace crate has no layering rule; add it to scripts/check-architecture.ps1 and ARCHITECTURE.md")
        continue
    }
    $rule = $allowed[$p.name]
    foreach ($d in $p.dependencies) {
        if ($members.ContainsKey($d.name)) {
            if ($rule -contains '*' -or $rule -contains $d.name) { continue }
            $edge = "$($p.name) -> $($d.name)"
            if ($exceptions.ContainsKey($edge)) { [void]$usedExceptions.Add($edge); continue }
            $errors.Add("forbidden dependency: $edge")
        }
        elseif ($guiDeps -contains $d.name -and $guiCrates -notcontains $p.name) {
            $errors.Add("forbidden GUI dependency: $($p.name) -> $($d.name)")
        }
    }
}

# Source rules: only these files may reference the given symbol.
$sourceRules = @(
    @{
        Pattern = 'Singletons::SETTINGS'
        Allowed = @('crates/lc-backend/src/settings.rs', 'crates/lc-store/src/')
        Why     = 'settings are read and written only through lc_backend::settings'
    }
)
foreach ($r in $sourceRules) {
    $hits = git grep -n --untracked --fixed-strings $r.Pattern -- 'crates/*.rs' 'apps/*.rs' 2>$null
    foreach ($h in $hits) {
        $file = ($h -split ':', 2)[0]
        if (-not ($r.Allowed | Where-Object { $file.StartsWith($_) })) {
            $errors.Add("$h -- $($r.Why)")
        }
    }
}

foreach ($edge in $exceptions.Keys) {
    if (-not $usedExceptions.Contains($edge)) {
        $errors.Add("stale exception '$edge' no longer occurs; remove it from scripts/check-architecture.ps1")
    }
}

if ($errors.Count -gt 0) {
    $errors | ForEach-Object { Write-Host "ERROR: $_" -ForegroundColor Red }
    exit 1
}
foreach ($edge in $usedExceptions) { Write-Host "known exception: $edge ($($exceptions[$edge]))" -ForegroundColor Yellow }
Write-Host "architecture check passed ($($meta.packages.Count) crates)"
