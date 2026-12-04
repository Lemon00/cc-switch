[CmdletBinding()]
param(
    [string]$Toolchain = 'stable-x86_64-pc-windows-gnu',
    [string]$GnuBin,
    [switch]$Release,
    [switch]$Offline,
    [ValidateRange(1, 64)]
    [int]$Jobs = 2
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-gnu'
$targetDir = Join-Path $repoRoot 'target/windows-gnu'
$profile = if ($Release) { 'release' } else { 'debug' }

if ($env:OS -ne 'Windows_NT') {
    throw 'This script requires Windows.'
}
if (-not $Toolchain.EndsWith("-$target")) {
    throw "Use a GNU host toolchain, for example 1.95-$target. An MSVC host with a GNU target is not sufficient."
}
foreach ($command in @('rustup', 'cargo')) {
    if (-not (Get-Command $command -ErrorAction SilentlyContinue)) {
        throw "Cannot find $command. Install Rust with rustup and reopen PowerShell."
    }
}
$installed = & rustup toolchain list
if ($LASTEXITCODE -ne 0) {
    throw 'Failed to list installed Rust toolchains.'
}
if (-not ($installed | Where-Object { ($_ -split '\s+')[0] -eq $Toolchain })) {
    throw "Toolchain not installed. Run: rustup toolchain install $Toolchain"
}

if (-not $GnuBin) {
    $gcc = Get-Command gcc.exe -CommandType Application -ErrorAction SilentlyContinue
    $candidates = @()
    if ($gcc) {
        $candidates += Split-Path -Parent $gcc.Source
    }
    $candidates += @('C:\msys64\ucrt64\bin', 'D:\msys64\ucrt64\bin')
    $GnuBin = $candidates | Where-Object {
        (Test-Path -LiteralPath (Join-Path $_ 'gcc.exe')) -and
        (Test-Path -LiteralPath (Join-Path $_ 'g++.exe')) -and
        (Test-Path -LiteralPath (Join-Path $_ 'ar.exe')) -and
        (Test-Path -LiteralPath (Join-Path $_ 'windres.exe'))
    } | Select-Object -First 1
}
if (-not $GnuBin) {
    throw 'Cannot find MinGW tools. Pass -GnuBin C:\msys64\ucrt64\bin (or your actual path).'
}
$GnuBin = (Resolve-Path -LiteralPath $GnuBin).Path
foreach ($tool in @('gcc.exe', 'g++.exe', 'ar.exe', 'windres.exe')) {
    if (-not (Test-Path -LiteralPath (Join-Path $GnuBin $tool) -PathType Leaf)) {
        throw "Missing MinGW tool: $(Join-Path $GnuBin $tool)"
    }
}

$buildEnvironment = @{
    PATH = "$GnuBin;$env:PATH"
    CC = Join-Path $GnuBin 'gcc.exe'
    CXX = Join-Path $GnuBin 'g++.exe'
    AR = Join-Path $GnuBin 'ar.exe'
    RC = Join-Path $GnuBin 'windres.exe'
    CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = Join-Path $GnuBin 'gcc.exe'
}
$previousEnvironment = @{}
foreach ($name in $buildEnvironment.Keys) {
    $previousEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}

Push-Location -LiteralPath $repoRoot
try {
    foreach ($name in $buildEnvironment.Keys) {
        [Environment]::SetEnvironmentVariable($name, $buildEnvironment[$name], 'Process')
    }
    & rustup run $Toolchain rustc --version
    if ($LASTEXITCODE -ne 0) {
        throw 'Failed to run the selected Rust toolchain.'
    }
    $cargoArgs = @(
        "+$Toolchain", 'build', '--locked',
        '--manifest-path', (Join-Path $repoRoot 'crates/cc-switch-cli/Cargo.toml'),
        '--bin', 'cc-switch-cli', '--target', $target,
        '--target-dir', $targetDir, '--jobs', "$Jobs"
    )
    if ($Release) { $cargoArgs += '--release' }
    if ($Offline) { $cargoArgs += '--offline' }

    Write-Host "Building Windows CLI/TUI ($profile); no desktop build or packaging."
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "CLI/TUI build failed (cargo exit code $LASTEXITCODE)."
    }

    $executable = Join-Path $targetDir "$target/$profile/cc-switch-cli.exe"
    Write-Host "Built: $executable"
    Write-Host ('Run TUI: & "{0}" tui' -f $executable)
    Write-Host ('Run Codex: & "{0}" --app codex tui' -f $executable)
} finally {
    foreach ($name in $previousEnvironment.Keys) {
        [Environment]::SetEnvironmentVariable($name, $previousEnvironment[$name], 'Process')
    }
    Pop-Location
}
