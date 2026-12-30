[CmdletBinding(DefaultParameterSetName='Build')]
param(
    [Parameter(ParameterSetName='Serve')][switch]$Serve,
    [Parameter(ParameterSetName='Serve')][switch]$IncludeHelper,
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
$clock = [Diagnostics.Stopwatch]::StartNew()
. (Join-Path $PSScriptRoot 'SetupTools.ps1')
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
    Write-StudioEvent INFO helper.start $clock 'Requesting loopback helper on port 8765. No job starts on connect.'
    try {
        if (-not (Test-Path -LiteralPath $helperExecutable -PathType Leaf)) { throw 'Native helper is missing. Run .\configurator\Studio.ps1 -Setup explicitly first.' }
        & $helperExecutable serve --repo $repoRoot
        $status = $LASTEXITCODE
    } catch {
        Write-StudioEvent ERROR helper.start $clock 'Cannot launch helper. Check the installation and the error below.'
        throw
    }
    if ($status -ne 0) { Write-StudioEvent ERROR helper.exit $clock "exit=$status Inspect ownership and write status before retrying." }
    else { Write-StudioEvent OK helper.exit $clock 'Helper stopped.' }
    exit $status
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
$previousTrunkColor = $env:TRUNK_COLOR
$previousAutoInstall = $env:RUSTUP_AUTO_INSTALL
$previousPath = $env:PATH
$previousToolchain = $env:RUSTUP_TOOLCHAIN
$setupLock = $null
$phase = 'preflight'
Push-Location -LiteralPath $PSScriptRoot
try {
    if ($IncludeHelper -and (-not $Serve -or $Port -ne 8080)) {
        throw 'Use -Serve -IncludeHelper on port 8080. The helper accepts only the approved Studio origins.'
    }
    # Trunk writes to stdout. Its NO_COLOR and TRUNK_COLOR options conflict,
    # even when inherited. Prefer plain output whenever a sink cannot use ANSI.
    $color = Test-StudioColor ([Console]::IsOutputRedirected) $Host.UI.SupportsVirtualTerminal (Test-Path Env:NO_COLOR) $env:TERM
    if (-not $color) {
        $env:TRUNK_COLOR = $null
        $env:NO_COLOR = 'true'
    }
    $env:RUSTUP_AUTO_INSTALL = '0'
    $env:RUSTUP_TOOLCHAIN = $toolchain
    Write-StudioEvent INFO $phase $clock "mode=$($PSCmdlet.ParameterSetName) toolchain=$toolchain target=wasm32-unknown-unknown"
    # Resolve the original Rust installation before adding repository tools to PATH.
    $rustup = Get-Command rustup.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -eq $rustup) {
        throw 'Rustup is missing. Install Rust for Windows x64 from https://rustup.rs, reopen PowerShell, then rerun configurator/Studio.ps1 -Setup. Install Visual Studio Build Tools with Desktop development with C++ and the Windows SDK when prompted. Nothing was installed.'
    }
    if ($Setup) {
        $phase = 'setup'
        . (Join-Path $PSScriptRoot 'SetupBootstrap.ps1')
        $cargo = Get-Command cargo.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($null -eq $cargo) {
            throw 'Rustup Cargo proxy missing. Repair the installation from https://rustup.rs then rerun -Setup. Nothing was installed.'
        }
        [IO.Directory]::CreateDirectory($toolRoot) | Out-Null
        $setupLock = Open-StudioSetupLock (Join-Path $toolRoot 'setup.lock')
        Write-StudioEvent INFO $phase $clock 'Installing ARM/Wasm targets, LLVM tools, pinned editor CLIs and checker. Downloads may occur.'
        Invoke-StudioBootstrap $repoRoot $rustup.Source "toolchain install $toolchain --profile minimal --component llvm-tools-preview --component rustfmt --component clippy --target thumbv8m.main-none-eabihf --target wasm32-unknown-unknown"
        Install-StudioDashboardTools -Repository $repoRoot -Cargo $cargo.Source -Toolchain $toolchain
        $env:PATH = (Join-Path $toolRoot 'bin') + [IO.Path]::PathSeparator + $previousPath
        Invoke-StudioSetupProcess $repoRoot @($cargo.Source,"+$toolchain",'install','trunk','--version','0.22.3','--locked','--root',$toolRoot) -Timeout 1800 -Stream
        Invoke-StudioSetupProcess $repoRoot @($cargo.Source,"+$toolchain",'install','wasm-bindgen-cli','--version','0.2.131','--locked','--root',$toolRoot) -Timeout 1800 -Stream
        Install-StudioReleaseTools -Repository $repoRoot
        Invoke-StudioSetupProcess $repoRoot @($cargo.Source,"+$toolchain",'build','--manifest-path',(Join-Path $repoRoot 'studio-helper/Cargo.toml'),'--locked','--target-dir',$helperRoot) -Timeout 1800 -Stream
        Invoke-StudioSetupProcess $repoRoot @($cargo.Source,"+$toolchain",'fetch','--manifest-path',(Join-Path $repoRoot 'configurator/Cargo.toml'),'--locked') -Timeout 1800 -Stream
        Write-StudioEvent OK $phase $clock 'Installed pinned tools, Binaryen 134.a and picotool 2.3.1. Checking MSVC/SDK and prerequisites.'
        $phase = 'setup.check'
        Invoke-StudioSetupProcess $repoRoot @($helperExecutable,'check','--repo',$repoRoot) -Stream -AllowFailure
        if ($LASTEXITCODE -ne 0) { Write-StudioEvent WARN $phase $clock "exit=$LASTEXITCODE Review missing prerequisites above." }
        exit $LASTEXITCODE
    }
    $env:PATH = (Join-Path $toolRoot 'bin') + [IO.Path]::PathSeparator + $previousPath
    # Fail before a long Wasm build, even if a different binary is on the global PATH.
    foreach ($pin in @(
        @{ Name='trunk'; Version='trunk 0.22.3' },
        @{ Name='wasm-bindgen'; Version='wasm-bindgen 0.2.131' },
        @{ Name='wasm-opt'; Version='wasm-opt version 134 (version_134.a)' }
    )) {
        $phase = "preflight.$($pin.Name)"
        $program = Join-Path $toolRoot "bin/$($pin.Name).exe"
        if (-not (Test-Path -LiteralPath $program -PathType Leaf)) { throw "Missing $($pin.Name). Run configurator/Studio.ps1 -Setup explicitly." }
        $version = Invoke-StudioSetupProcess $repoRoot @($program,'--version')
        if ($LASTEXITCODE -ne 0 -or ($version -join "`n").Trim() -cne $pin.Version) {
            throw "Expected $($pin.Version) in target/configurator-tools/bin. Run configurator/Studio.ps1 -Setup."
        }
        Write-StudioEvent OK $phase $clock $pin.Version
    }
    $phase = 'preflight.wasm'
    $targets = Invoke-StudioSetupProcess $repoRoot @($rustup.Source,'target','list','--installed','--toolchain',$toolchain)
    if ($LASTEXITCODE -ne 0 -or $targets -notcontains 'wasm32-unknown-unknown') { throw 'Pinned Wasm target is missing. Run -Setup.' }
    # Existing static editor build/serve workflow. No implicit rustup/cargo installation.
    Write-StudioEvent OK $phase $clock 'Wasm target checked. Release build uses locked offline dependencies.'
    if ($Serve) {
        $phase = 'serve'
        Write-StudioEvent INFO $phase $clock "Starting http://127.0.0.1:$Port/ with live reload. Wait for Trunk to confirm the build and listener."
        if ($Port -ne 8080) { Write-StudioEvent WARN serve.origin $clock 'Editor only. The local helper accepts Studio on port 8080.' }
        elseif ($IncludeHelper) { Write-StudioEvent INFO serve.logs $clock 'Combined console. Connect from Build & Flash. Browser warning/error relay still requires Diagnostics opt-in.' }
        else { Write-StudioEvent INFO serve.logs $clock 'Build and reload logs here. Use -Serve -IncludeHelper for a shared console, or start Studio.ps1 -Helper separately.' }
        if ($env:RUST_LOG) { Write-StudioEvent INFO serve.filter $clock 'RUST_LOG is set. Clear it for the default Trunk build and listener messages.' }
        if ($IncludeHelper) {
            if (-not (Test-Path -LiteralPath $helperExecutable -PathType Leaf)) { throw 'Native helper is missing. Run configurator/Studio.ps1 -Setup.' }
            & $helperExecutable serve --with-editor --repo $repoRoot
        } else {
            & $trunk serve --release --locked --offline --address 127.0.0.1 --port $Port
        }
    } else {
        $phase = 'build'
        Write-StudioEvent INFO $phase $clock 'Compiling the Studio editor.'
        & $trunk build --release --locked --offline
    }
    if ($LASTEXITCODE -ne 0) {
        if ($IncludeHelper) { throw "Combined server exited with code $LASTEXITCODE. Check ports 8080/8765 and helper cleanup before retrying." }
        throw "Trunk exited with code $LASTEXITCODE. Check the build output and locked offline dependencies."
    }
    if ($Serve) { Write-StudioEvent INFO serve.exit $clock 'Trunk exited. The editor is no longer served by this process.' }
    else { Write-StudioEvent OK build $clock 'Editor built in configurator/dist.' }
} catch {
    $hint = if ($phase -eq 'serve') { "Check loopback port $Port and the Trunk output." }
            elseif ($phase -eq 'build') { 'Check the compiler output. Missing dependencies require explicit Setup.' }
            else { 'Review the prerequisite error below. No automatic retry.' }
    Write-StudioEvent ERROR $phase $clock $hint
    throw
} finally {
    if ($null -ne $setupLock) { $setupLock.Dispose() }
    $env:NO_COLOR = $previousColor
    $env:TRUNK_COLOR = $previousTrunkColor
    $env:RUSTUP_AUTO_INSTALL = $previousAutoInstall
    $env:PATH = $previousPath
    $env:RUSTUP_TOOLCHAIN = $previousToolchain
    Pop-Location
}
