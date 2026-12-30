[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$')][string]$Name,
    [ValidateSet('stock', '280-70')][string]$Profile = 'stock',
    [switch]$Expert
)
$ErrorActionPreference = 'Stop'
$repository = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
. (Join-Path $repository 'configurator/SetupTools.ps1')
$arguments = @('probe-build', $Name, '--tool', 'ngm-collector', '--profile', $Profile)
if ($Expert) { $arguments += '--expert' }
Push-Location -LiteralPath $repository
try {
    $runner = Open-StudioRunner $repository
    try {
        & $runner.Name @arguments
        if ($LASTEXITCODE -ne 0) { throw 'ngm-collector build or practical image admission failed' }
    } finally { $runner.Dispose() }
} finally { Pop-Location }
