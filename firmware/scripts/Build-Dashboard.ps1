[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9][A-Za-z0-9_-]*$')][string]$Name,
    [string]$Profile = 'stock',
    [ValidateSet('Demo', 'Vehicle')][string]$Mode = 'Demo',
    [string]$Config,
    [switch]$SerialDisplay,
    [switch]$FullOutline,
    [string]$CpuHz,
    [string]$SpiHz,
    [string]$VselMv,
    [ValidateSet('3','2','s','z')][string]$Optimization = '3',
    [bool]$FrameTrace = $true,
    [bool]$TeTrace = $true,
    [switch]$FullFrame,
    [switch]$Expert,
    [string]$StartupProfile,
    [string]$StartupAsset
)
$ErrorActionPreference = 'Stop'
$firmwareRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $firmwareRoot '..')).Path
. (Join-Path $repoRoot 'configurator/SetupTools.ps1')
# The shared Rust parser owns exact catalogue aliases, defaults and closed feature selection.

$selection = @('--mode',$Mode.ToLowerInvariant(),'--optimization',$Optimization,
    '--simple-outline',(-not $FullOutline).ToString().ToLowerInvariant(),
    '--serial-display',$SerialDisplay.IsPresent.ToString().ToLowerInvariant(),
    '--full-frame',$FullFrame.IsPresent.ToString().ToLowerInvariant(),
    '--frame-trace',$FrameTrace.ToString().ToLowerInvariant(),
    '--te-trace',$TeTrace.ToString().ToLowerInvariant())
$customPresent = @('CpuHz','SpiHz','VselMv' | Where-Object { $PSBoundParameters.ContainsKey($_) })
if ($customPresent.Count -gt 0) {
    if ($PSBoundParameters.ContainsKey('Profile')) { throw 'Explicit Profile conflicts with custom clock' }
    if ($customPresent.Count -ne 3) { throw 'Custom clock requires CpuHz, SpiHz and VselMv' }
    $selection += @('--cpu-hz',$CpuHz,'--spi-hz',$SpiHz,'--vsel-mv',$VselMv)
} else { $selection += @('--profile',$Profile) }
$compatibilityExpert = $PSBoundParameters.ContainsKey('Profile') -and $Profile -ceq '280-70'
$selection += @('--expert',($Expert.IsPresent -or $compatibilityExpert).ToString().ToLowerInvariant())
# Legacy argument parsing strips embedded quotes and can turn an invalid alias
# into a valid one. Neither quotes nor NUL belong to any Rust option token.
foreach ($token in $selection) {
    if ($token.Contains('"') -or $token.Contains([char]0)) { throw 'Invalid build option character' }
}
$arguments = @('dashboard-build', $Name, '--firmware')

if ($PSBoundParameters.ContainsKey('StartupAsset') -and -not $PSBoundParameters.ContainsKey('StartupProfile')) {
    throw 'StartupAsset requires StartupProfile'
}
# Resolve against the caller's directory before changing to the repository root.
$inputs = [ordered]@{Config='--dashboard-config'; StartupProfile='--startup-profile'; StartupAsset='--startup-asset'}
foreach ($key in $inputs.Keys) {
    if (-not $PSBoundParameters.ContainsKey($key)) { continue }
    $path = $PSBoundParameters[$key]
    if ([string]::IsNullOrWhiteSpace($path)) { throw "$key must name a file" }
    $selected = Resolve-Path -LiteralPath $path
    if ($selected.Provider.Name -cne 'FileSystem' -or -not [IO.File]::Exists($selected.ProviderPath)) {
        throw "$key must name a local file"
    }
    $arguments += @($inputs[$key], $selected.ProviderPath)
}
Push-Location -LiteralPath $repoRoot
$runner = $null
try {
    # Build, verify memory/flash helpers and freeze exact sources/config/ELF.
    # The capture refuses existing names. It never opens or flashes a device.
    $runner = Open-StudioRunner $repoRoot
    $normalized = (& $runner.Name dashboard-options @selection) -join "`n"
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($normalized) -or
        [Text.Encoding]::UTF8.GetByteCount($normalized) -gt 4096) { throw 'Invalid normalized build options' }
    # This closed Rust recipe contains only fixed identifiers, numbers and booleans.
    # Keep paths separate. PowerShell 7.2 and Legacy consume one layer of quoting.
    if ($normalized.Contains('\') -or $normalized -match '\s') { throw 'Unexpected build option encoding' }
    if ($PSVersionTable.PSVersion -lt [version]'7.3' -or $PSNativeCommandArgumentPassing -eq 'Legacy') {
        $normalized = $normalized.Replace('"','\"')
    }
    $arguments += @('--options-json', $normalized)
    & $runner.Name @arguments
    if ($LASTEXITCODE -ne 0) { throw "Dashboard build failed (exit $LASTEXITCODE)" }
} finally {
    try { if ($null -ne $runner) { $runner.Dispose() } } finally { Pop-Location }
}
