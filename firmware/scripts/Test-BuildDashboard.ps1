param([string]$Wrapper = (Join-Path $PSScriptRoot 'Build-Dashboard.ps1'))
$ErrorActionPreference = 'Stop'
$global:task2Captured = @()
$global:task2CaptureExit = 0
# Run the real Rust normalizer through an isolated launcher fixture. Intercept
# only the final compilation, retaining its exact argv and exit-code contract.
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
Push-Location -LiteralPath $repo
try {
    & cargo build --locked --offline -p dashboard-tools --target-dir (Join-Path $repo 'target')
    if ($LASTEXITCODE -ne 0) { throw 'Unable to build the actual dashboard options producer' }
} finally { Pop-Location }
$normalizer = Join-Path $repo 'target/debug/dashboard-tools.exe'
function Invoke-WrapperFixture {
    if ($args[0] -ceq 'dashboard-options') {
        & $normalizer @args
    } elseif ($args[0] -ceq 'dashboard-build') {
        $global:task2Captured = @($args)
        $global:LASTEXITCODE = $global:task2CaptureExit
    } else { throw 'Unexpected command in build wrapper' }
}
$parent = [IO.Path]::GetFullPath((Join-Path $repo 'target'))
$test = Join-Path $parent ('wrapper-' + [guid]::NewGuid().ToString('N'))
[void](New-Item -ItemType Directory -Path $test -ErrorAction Stop)
try {
    [void][IO.Directory]::CreateDirectory((Join-Path $test 'firmware/scripts'))
    [void][IO.Directory]::CreateDirectory((Join-Path $test 'configurator'))
    Copy-Item -LiteralPath $Wrapper -Destination (Join-Path $test 'firmware/scripts/Build-Dashboard.ps1')
    $Wrapper = Join-Path $test 'firmware/scripts/Build-Dashboard.ps1'
    @'
function Open-StudioRunner {
    $fixture = [pscustomobject]@{ Name = 'Invoke-WrapperFixture' }
    $fixture | Add-Member -MemberType ScriptMethod -Name Dispose -Value { $this.Name = $null }
    return $fixture
}
'@ | Set-Content -LiteralPath (Join-Path $test 'configurator/SetupTools.ps1')

function Assert($Condition, $Message) { if (-not $Condition) { throw $Message } }
function Options {
    $at = [Array]::IndexOf($global:task2Captured, '--options-json')
    Assert ($at -ge 0) 'wrapper must pass normalized options rather than a private feature selector'
    # This fixture is a PowerShell function, so it sees the string before native parsing.
    $wire = $global:task2Captured[$at + 1]
    if ($PSVersionTable.PSVersion -lt [version]'7.3' -or $PSNativeCommandArgumentPassing -eq 'Legacy') {
        $wire = $wire.Replace('\"','"')
    }
    return ($wire | ConvertFrom-Json)
}
& $wrapper -Name wrapper-default
$options = Options
Assert ($options.requested.mode -eq 'demo') 'Demo default'
Assert ($options.requested.clock.named -eq 'stock') 'Stock default'
Assert ($options.requested.frame_trace -and $options.requested.te_trace) 'trace defaults'
Assert ($options.features -contains 'cpu150-spi62-1v10') 'explicit normalized Stock'
& $wrapper -Name wrapper280 -Profile '280-70'
Assert ((Options).requested.expert) 'established explicit280 compatibility'
& $wrapper -Name wrapper-options -Mode Vehicle -Profile '150-15' -Optimization s -FrameTrace $false -TeTrace $false -FullOutline -SerialDisplay -FullFrame
$options = Options
Assert ($options.requested.mode -eq 'vehicle') 'Vehicle'
Assert (-not $options.requested.simple_outline -and -not $options.requested.frame_trace -and -not $options.requested.te_trace) 'explicit false'
Assert ($options.requested.optimization -eq 'size_s' -and $options.requested.serial_display -and $options.requested.full_frame) 'alternate options'
& $wrapper -Name wrapper-custom -CpuHz '50000000' -SpiHz '25000000' -VselMv '1100' -Expert -Optimization 2
Assert ((Options).clock.actual_cpu_hz -eq 50000000) 'full-Hz custom clock'
$spacedConfig = Join-Path ([IO.Path]::GetTempPath()) ('task2 config with spaces ' + [guid]::NewGuid().ToString('N') + '.eav')
try {
    [IO.File]::WriteAllBytes($spacedConfig,[byte[]]@(1,2,3))
    & $wrapper -Name wrapper-spaces -Config $spacedConfig
    $at = [Array]::IndexOf($global:task2Captured,'--dashboard-config')
    Assert ($at -ge 0 -and $global:task2Captured[$at + 1] -ceq (Resolve-Path -LiteralPath $spacedConfig).Path) 'Config path with spaces changed'
    Assert ($global:task2Captured -cnotcontains '--startup-profile') 'Unexpected startup input on dashboard-only build'
    $startup = Join-Path $test 'profile with spaces.easp'
    $artwork = Join-Path $test 'asset with spaces.easa'
    Copy-Item -LiteralPath $spacedConfig -Destination $startup
    Copy-Item -LiteralPath $spacedConfig -Destination $artwork
    & $wrapper -Name procedural -StartupProfile $startup
    $at = [Array]::IndexOf($global:task2Captured, '--startup-profile')
    Assert ($at -ge 0 -and $global:task2Captured[$at + 1] -ceq $startup) 'Explicit startup profile lost'
    Assert ($global:task2Captured -cnotcontains '--startup-asset') 'Unexpected artwork argument on procedural build'
    Push-Location -LiteralPath $test
    try {
        & $wrapper -Name artwork -Config $spacedConfig -StartupProfile './profile with spaces.easp' -StartupAsset './asset with spaces.easa'
    } finally { Pop-Location }
    foreach ($pair in @(@('--startup-profile', $startup), @('--startup-asset', $artwork))) {
        $at = [Array]::IndexOf($global:task2Captured, $pair[0])
        Assert ($at -ge 0 -and $global:task2Captured[$at + 1] -ceq $pair[1]) "Missing or incorrect $($pair[0])"
    }
} finally { if (Test-Path -LiteralPath $spacedConfig) { Remove-Item -LiteralPath $spacedConfig } }
foreach ($request in @(
    @{Name='bad'; StartupAsset=$artwork},
    @{Name='bad'; StartupProfile=$test},
    @{Name='bad'; StartupProfile=' '},
    @{Name='bad'; StartupProfile=$startup; StartupAsset=''},
    @{Name='bad'; StartupProfile=$startup; StartupAsset=(Join-Path $test 'absent.easa')},
    @{Name='bad'; Profile='132-66'},
    @{Name='bad'; CpuHz='50000000'; SpiHz='25000000'; VselMv='1100'},
    @{Name='bad'; Profile='stock'; CpuHz='50000000'; SpiHz='25000000'; VselMv='1100'; Expert=$true},
    @{Name='bad'; CpuHz='50000000'; Expert=$true},
    @{Name='bad'; Profile='made-up'},
    @{Name='bad'; CpuHz='5e7'; SpiHz='25000000'; VselMv='1100'; Expert=$true}
)) {
    $global:task2Captured = @()
    $rejected = $false
    try { & $wrapper @request } catch { $rejected = $true }
    Assert $rejected 'invalid options must fail before capture'
    Assert ($global:task2Captured.Count -eq 0) 'invalid options dispatched capture'
}
$beforeLocation = (Get-Location).Path
$global:task2CaptureExit = 7
$failed = $false
try {
    & $wrapper -Name wrapper-capture-failure
} catch {
    $failed = $_.Exception.Message -match 'Dashboard build failed \(exit 7\)'
} finally {
    $global:task2CaptureExit = 0
}
Assert $failed 'capture failure must propagate its exact exit status'
Assert ((Get-Location).Path -ceq $beforeLocation) 'capture failure changed caller location'
# The real executable must accept the normalized JSON, then reject an inherited
# build override before invoking the compiler or reserving any capture directory.
@'
function Open-StudioRunner {
    return [IO.File]::OpenRead($normalizer)
}
'@ | Set-Content -LiteralPath (Join-Path $test 'configurator/SetupTools.ps1')
function Test-NativeDashboardOptions([string]$Passing) {
    $PSNativeCommandArgumentPassing = $Passing
    $PSNativeCommandUseErrorActionPreference = $false
    $nativeLog = Join-Path $test "arguments-$Passing.log"
    $failed = $false
    $previousIncremental = $env:CARGO_INCREMENTAL
    try {
        $env:CARGO_INCREMENTAL = '0'
        & $wrapper -Name native-options -Profile '150-15' -Mode Vehicle 2> $nativeLog
    } catch {
        $failed = $_.Exception.Message -match 'Dashboard build failed \(exit 1\)'
    } finally {
        $env:CARGO_INCREMENTAL = $previousIncremental
    }
    Assert ($failed -and (Select-String -Quiet -SimpleMatch 'unset compiler, Cargo, startup, DEFMT and clock overrides' -LiteralPath $nativeLog)) "Native options did not round-trip in $Passing"
    foreach ($request in @(
        @{Profile='sto"ck'},
        @{CpuHz='50"000000'; SpiHz='25000000'; VselMv='1100'; Expert=$true},
        @{Profile="stock$([char]0)extra"}
    )) {
        $rejected = $false
        try {
            & $wrapper -Name unsafe-options @request
        } catch {
            $rejected = $_.Exception.Message -match 'Invalid build option character'
        }
        Assert $rejected "Invalid option crossed the native boundary in $Passing"
    }
}
Test-NativeDashboardOptions 'Legacy'
if ($PSVersionTable.PSVersion -ge [version]'7.3') {
    Test-NativeDashboardOptions 'Standard'
    Test-NativeDashboardOptions 'Windows'
}
# Expected native failures have been asserted; report the harness result to CI.
$global:LASTEXITCODE = 0
'Wrapper normalization, native JSON transport and rejection contracts passed. No firmware compiled or device opened.'

} finally {
    $resolved = (Resolve-Path -LiteralPath $test).Path
    if ([IO.Path]::GetDirectoryName($resolved) -cne $parent -or [IO.Path]::GetFileName($resolved) -cnotmatch '^wrapper-[0-9a-f]{32}$' -or
        ([IO.File]::GetAttributes($resolved) -band [IO.FileAttributes]::ReparsePoint)) { throw 'Invalid wrapper cleanup directory' }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
