[CmdletBinding(DefaultParameterSetName='Build')]
param(
    [Parameter(ParameterSetName='Serve')][switch]$Serve,
    [Parameter(Mandatory,ParameterSetName='Helper')][switch]$Helper,
    [Parameter(Mandatory,ParameterSetName='Check')][switch]$Check,
    [Parameter(ParameterSetName='Check')][switch]$Json,
    [Parameter(Mandatory,ParameterSetName='Setup')][switch]$Setup,
    [Parameter(ParameterSetName='Serve')][ValidateRange(1024,65535)][int]$Port = 8080
)
if ($PSVersionTable.PSVersion -lt [version]'7.2') {
    throw 'Studio requires PowerShell 7.2 or newer. Install a current supported PowerShell from https://aka.ms/powershell, then rerun this command using pwsh. Nothing was installed.'
}
$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$toolRoot = Join-Path $repoRoot 'target/configurator-tools'
$trunk = Join-Path $toolRoot 'bin/trunk.exe'
$helperRoot = Join-Path $repoRoot 'target/studio-helper'
$helperExecutable = Join-Path $helperRoot 'debug/studio-helper.exe'
$toolchainText = Get-Content -LiteralPath (Join-Path $repoRoot 'rust-toolchain.toml') -Raw
if ([regex]::Matches($toolchainText, '(?m)^\s*(channel|"channel"|''channel'')\s*=').Count -ne 1 -or
    $toolchainText -cnotmatch '(?m)^channel = "(nightly-\d{4}-\d{2}-\d{2})"\s*$') {
    throw 'Expected one dated nightly in rust-toolchain.toml'
}
$toolchain = $Matches[1]
if (-not [Environment]::Is64BitOperatingSystem -or [Environment]::OSVersion.Platform -ne 'Win32NT' -or [Environment]::OSVersion.Version.Major -lt 10 -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') { throw 'Native Studio launcher requires Windows 10/11 x64. Static browser editing/export is independent.' }
if ($Helper) {
    if (-not (Test-Path -LiteralPath $helperExecutable -PathType Leaf)) { throw 'Native helper is missing. Run .\configurator\Studio.ps1 -Setup explicitly first.' }
    & $helperExecutable serve --repo $repoRoot
    exit $LASTEXITCODE
}
if ($Check) {
    if (-not (Test-Path -LiteralPath $helperExecutable -PathType Leaf)) {
        if ($Json) { '{"schema_version":1,"ready":false,"checks":[{"id":"native_helper","status":"missing","required":true,"evidence":"Run configurator/Studio.ps1 -Setup to compile the prerequisite checker"}]}' }
        else { Write-Output 'Prerequisite checker is missing. Run .\configurator\Studio.ps1 -Setup explicitly. Check did not install or build anything.' }
        exit 4
    }
    $checkArgs = @('check', '--repo', $repoRoot)
    if ($Json) { $checkArgs += '--json' }
    & $helperExecutable @checkArgs
    exit $LASTEXITCODE
}
$previousColor = $env:NO_COLOR
$previousAutoInstall = $env:RUSTUP_AUTO_INSTALL
$previousPath = $env:PATH
$previousToolchain = $env:RUSTUP_TOOLCHAIN
$setupLock = $null
Push-Location -LiteralPath $PSScriptRoot
try {
    $env:NO_COLOR = 'true'
    $env:RUSTUP_AUTO_INSTALL = '0'
    $env:RUSTUP_TOOLCHAIN = $toolchain
    . (Join-Path $PSScriptRoot 'SetupTools.ps1')
    # Resolve the original Rust installation before adding repository tools to PATH.
    $rustup = Get-Command rustup.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -eq $rustup) {
        throw 'Rustup is missing. Install Rust for Windows x64 from https://rustup.rs, reopen PowerShell, then rerun configurator/Studio.ps1 -Setup. Install Visual Studio Build Tools with Desktop development with C++ and the Windows SDK when prompted. Nothing was installed.'
    }
    if ($Setup) {
        . (Join-Path $PSScriptRoot 'SetupBootstrap.ps1')
        $cargo = Get-Command cargo.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($null -eq $cargo) {
            throw 'Rustup Cargo proxy missing. Repair the installation from https://rustup.rs then rerun -Setup. Nothing was installed.'
        }
        [IO.Directory]::CreateDirectory($toolRoot) | Out-Null
        $setupLock = Open-StudioSetupLock (Join-Path $toolRoot 'setup.lock')
        Write-Host "Explicit setup: $toolchain, ARM/Wasm targets, LLVM tools, pinned editor CLIs and the prerequisite checker. Downloads may occur."
        Invoke-StudioBootstrap $repoRoot $rustup.Source "toolchain install $toolchain --profile minimal --component llvm-tools-preview --component rustfmt --component clippy --target thumbv8m.main-none-eabihf --target wasm32-unknown-unknown"
        Install-StudioDashboardTools -Repository $repoRoot -Cargo $cargo.Source -Toolchain $toolchain
        $env:PATH = (Join-Path $toolRoot 'bin') + [IO.Path]::PathSeparator + $previousPath
        Invoke-StudioSetupProcess $repoRoot @($cargo.Source,"+$toolchain",'install','trunk','--version','0.22.3','--locked','--root',$toolRoot) -Timeout 1800 -Stream
        Invoke-StudioSetupProcess $repoRoot @($cargo.Source,"+$toolchain",'install','wasm-bindgen-cli','--version','0.2.131','--locked','--root',$toolRoot) -Timeout 1800 -Stream
        Install-StudioReleaseTools -Repository $repoRoot
        Invoke-StudioSetupProcess $repoRoot @($cargo.Source,"+$toolchain",'build','--manifest-path',(Join-Path $repoRoot 'studio-helper/Cargo.toml'),'--locked','--target-dir',$helperRoot) -Timeout 1800 -Stream
        Invoke-StudioSetupProcess $repoRoot @($cargo.Source,"+$toolchain",'fetch','--manifest-path',(Join-Path $repoRoot 'configurator/Cargo.toml'),'--locked') -Timeout 1800 -Stream
        Write-Host 'Setup installed the pinned Rust/editor tools, Binaryen 134.a and picotool 2.3.1. MSVC/SDK may still require the manual steps listed by Check.'
        Invoke-StudioSetupProcess $repoRoot @($helperExecutable,'check','--repo',$repoRoot) -Stream -AllowFailure
        exit $LASTEXITCODE
    }
    if (-not (Test-Path -LiteralPath $trunk -PathType Leaf)) { throw 'Trunk is missing. Run .\configurator\Studio.ps1 -Setup explicitly first.' }
    $env:PATH = (Join-Path $toolRoot 'bin') + [IO.Path]::PathSeparator + $previousPath
    $version = Invoke-StudioSetupProcess $repoRoot @($trunk,'--version')
    if ($LASTEXITCODE -ne 0 -or $version.Trim() -ne 'trunk 0.22.3') { throw 'Expected Trunk 0.22.3 in target/configurator-tools/bin. Run -Setup.' }
    $targets = Invoke-StudioSetupProcess $repoRoot @($rustup.Source,'target','list','--installed','--toolchain',$toolchain)
    if ($LASTEXITCODE -ne 0 -or $targets -notcontains 'wasm32-unknown-unknown') { throw 'Pinned Wasm target is missing. Run -Setup.' }
    # Existing static editor build/serve workflow. No implicit rustup/cargo installation.
    if ($Serve) { & $trunk serve --release --locked --offline --address 127.0.0.1 --port $Port }
    else { & $trunk build --release --locked --offline }
    if ($LASTEXITCODE -ne 0) { throw 'Studio build or server failed. Missing locked dependencies require an explicit setup/fetch step.' }
} finally {
    if ($null -ne $setupLock) { $setupLock.Dispose() }
    $env:NO_COLOR = $previousColor
    $env:RUSTUP_AUTO_INSTALL = $previousAutoInstall
    $env:PATH = $previousPath
    $env:RUSTUP_TOOLCHAIN = $previousToolchain
    Pop-Location
}
