param([ValidateSet('producer','writer')][string]$BootstrapFixture)
$ErrorActionPreference = 'Stop'
$fixtureParent = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../target'))
$prefix = 's-'.PadRight([Math]::Max(2, 70 - $fixtureParent.Length), 'x')
if ($BootstrapFixture) {
    # The producer and its grandchild stay in the bootstrap Job with live inherited pipes.
    $folder = (Get-Location).Path
    $target = $fixtureParent
    if ([IO.Path]::GetDirectoryName($folder) -cne $target -or [IO.Path]::GetFileName($folder) -cnotmatch ('^' + [regex]::Escape($prefix) + '[a-z0-9]{8}\.[a-z0-9]{3}$')) {
        throw 'Heartbeat test requires its isolated directory.'
    }
    if ($BootstrapFixture -eq 'producer') {
        & (Get-Process -Id $PID).Path -NoProfile -NonInteractive -File $PSCommandPath -BootstrapFixture writer
        exit $LASTEXITCODE
    }
    $heartbeat = [IO.File]::Open((Join-Path $folder 'heartbeat'), 'CreateNew', 'Write', 'ReadWrite')
    try {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while ($clock.Elapsed.TotalSeconds -lt 20) {
            $heartbeat.WriteByte(1)
            $heartbeat.Flush()
            [Threading.Thread]::Sleep(10)
        }
    } finally { $heartbeat.Dispose() }
    throw 'Heartbeat survived the bootstrap deadline.'
}
. (Join-Path $PSScriptRoot 'SetupTools.ps1')
. (Join-Path $PSScriptRoot 'SetupBootstrap.ps1')
if (-not (Test-StudioColor $false $true $false 'xterm') -or
    (Test-StudioColor $true $true $false 'xterm') -or
    (Test-StudioColor $false $false $false 'xterm') -or
    (Test-StudioColor $false $true $true 'xterm') -or
    (Test-StudioColor $false $true $false 'dumb')) { throw 'Launcher colour policy changed' }
foreach ($level in 'INFO','OK','WARN','ERROR') {
    $plain = Format-StudioEvent $level 'serve.test' 37 'fixture' $false
    $ansi = Format-StudioEvent $level 'serve.test' 37 'fixture' $true
    if ($plain -cne "$level studio/serve.test pid=$PID +37ms fixture" -or
        $ansi -ceq $plain -or ($ansi -replace '\x1b\[[0-9;]+m','') -cne $plain) {
        throw "Unexpected launcher metadata for $level"
    }
}
# The stock Windows shell must fail before setup probes or installs tools.
$legacyShell = Join-Path $env:SystemRoot 'System32/WindowsPowerShell/v1.0/powershell.exe'
$originalPath = $env:PATH
try {
    $env:PATH = ''
    # This process-only policy lets the fixture reach our version guard without
    # depending on the host's script policy; no machine/user policy is changed.
    $legacyOutput = (& $legacyShell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'Studio.ps1') -Setup 2>&1) -join "`n"
    if ($LASTEXITCODE -eq 0 -or $legacyOutput -notlike '*PowerShell 7.2 or newer*pwsh*') {
        throw 'Legacy shell reached setup without an actionable shell prerequisite failure'
    }
} finally { $env:PATH = $originalPath }
$global:LASTEXITCODE = 0
foreach ($name in @('Studio.ps1', 'SetupTools.ps1', 'SetupBootstrap.ps1')) {
    $tokens = $null; $errors = $null
    [Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot $name), [ref]$tokens, [ref]$errors) | Out-Null
    if ($errors.Count) { throw ($errors | Out-String) }
}
# Exercise the actual launcher with no executable search path; no installer can run.
$originalPath = $env:PATH
$missingRustup = $false
try {
    $env:PATH = ''
    try { & (Join-Path $PSScriptRoot 'Studio.ps1') -Setup }
    catch { $missingRustup = $_.Exception.Message -like '*Rustup is missing*https://rustup.rs*Nothing was installed*' }
} finally { $env:PATH = $originalPath }
if (-not $missingRustup) { throw 'Cold Setup did not reject missing rustup before installation' }
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$pwsh = (Get-Process -Id $PID).Path
foreach ($options in @(@('-IncludeHelper'),@('-Serve','-IncludeHelper','-Port','9797'))) {
    $failure = (& $pwsh -NoProfile -File (Join-Path $PSScriptRoot 'Studio.ps1') @options 2>&1) -join ' '
    if ($LASTEXITCODE -eq 0 -or $failure -notlike '*Use -Serve -IncludeHelper on port 8080*') {
        throw "Combined console started without the approved port and Serve switch: $failure"
    }
}
# Force a predictable offline failure before launching Trunk. Never bind a port.
$probeOutput = try {
    $env:PATH = ''
    & $pwsh -NoProfile -File (Join-Path $PSScriptRoot 'Studio.ps1') -Serve -Port 8787 2>&1
} finally { $env:PATH = $originalPath }
if ($LASTEXITCODE -eq 0 -or ($probeOutput -join ' ') -cnotmatch 'INFO studio/preflight .*mode=Serve .*ERROR studio/preflight ') {
    throw 'Missing staged Serve failure context'
}
# The bootstrap owns both child pipes before the pinned Rust binary exists.
Invoke-StudioBootstrap $repo $env:ComSpec '/d /q /c echo abcd' -StreamLimit 6
foreach ($case in @(
    @{ Exe = $env:ComSpec; Arguments = '/d /q /c echo abcd'; Limit = 0; Match = '*stdout exceeded*' },
    @{ Exe = $env:ComSpec; Arguments = '/d /q /c echo abcd 1>&2'; Limit = 0; Match = '*stderr exceeded*' },
    @{ Exe = $env:ComSpec; Arguments = '/d /q /c exit 7'; Limit = 0; Match = '*exit 7*' },
    @{ Exe = $pwsh; Arguments = '-NoProfile -NonInteractive -Command "Start-Sleep 30"'; Limit = 4096; Match = '*exceeded 1 seconds*' }
)) {
    $rejected = $false
    try { Invoke-StudioBootstrap $repo $case.Exe $case.Arguments -Timeout 1 -StreamLimit $case.Limit }
    catch { $rejected = $_.Exception.Message -like $case.Match; if (-not $rejected) { throw } }
    if (-not $rejected) { throw "Bootstrap did not report $($case.Match)" }
}
$fixture = [IO.Path]::GetTempFileName()
try {
    [IO.File]::WriteAllText($fixture, 'verified fixture')
    $hash = (Get-FileHash -LiteralPath $fixture).Hash
    # A valid cached archive must not attempt network access.
    Get-StudioReleaseArchive -Uri 'invalid://must-not-download' -Sha256 $hash -Path $fixture
    $rejected = $false
    try { Get-StudioReleaseArchive -Uri 'invalid://must-not-download' -Sha256 ('0' * 64) -Path $fixture }
    catch { $rejected = $_.Exception.Message -like '*hash/size mismatch*' }
    if (-not $rejected) { throw 'Mismatched archive was accepted' }
    $stream = [IO.File]::OpenWrite($fixture)
    try { $stream.SetLength(134217729) } finally { $stream.Dispose() }
    $rejected = $false
    try { Get-StudioReleaseArchive -Uri 'invalid://must-not-download' -Sha256 $hash -Path $fixture }
    catch { $rejected = $_.Exception.Message -like '*hash/size mismatch*' }
    if (-not $rejected) { throw 'Oversized archive was accepted' }
} finally {
    Remove-Item -LiteralPath $fixture
    if (Test-Path -LiteralPath ($fixture + '.lock')) { Remove-Item -LiteralPath ($fixture + '.lock') }
}
# Keep MSVC linker outputs below its path bound, independently of the user's TEMP directory.
$temporaryRoot = [IO.Path]::GetFullPath((Join-Path $repo 'target'))
[void][IO.Directory]::CreateDirectory($temporaryRoot)
Assert-StudioOrdinaryPath $temporaryRoot
# Exercise the long hosted checkout, including the nested offline fixture.
$testRoot = Join-Path $temporaryRoot ($prefix + [IO.Path]::GetRandomFileName())
[IO.Directory]::CreateDirectory($testRoot) | Out-Null
try {
    $rejected = $false
    try {
        Invoke-StudioBootstrap $testRoot $pwsh "-NoProfile -NonInteractive -File `"$PSCommandPath`" -BootstrapFixture producer" -Timeout 3
    } catch { $rejected = $_.Exception.Message -like '*Bootstrap exceeded 3 seconds*' }
    if (-not $rejected) { throw 'Bootstrap failed to apply the tree deadline.' }
    $heartbeat = Join-Path $testRoot 'heartbeat'
    $stopped = (Get-Item -LiteralPath $heartbeat).Length
    [Threading.Thread]::Sleep(180)
    if ($stopped -le 0 -or (Get-Item -LiteralPath $heartbeat).Length -ne $stopped) {
        throw 'Bootstrap did not stop the live grandchild.'
    }
    # Compile a real locked runner in an isolated copy using dependencies fetched by CI.
    # Do not publish into an existing installation or invoke rustup installation.
    $cargo = (Get-Command cargo.exe -CommandType Application | Select-Object -First 1).Source
    foreach ($item in 'Cargo.toml','Cargo.lock','rust-toolchain.toml','.cargo','crates') {
        Copy-Item -LiteralPath (Join-Path $repo $item) -Destination $testRoot -Recurse
    }
    $pin = Get-Content -LiteralPath (Join-Path $testRoot 'rust-toolchain.toml') -Raw
    if ($pin -cnotmatch '(?m)^channel = "(nightly-\d{4}-\d{2}-\d{2})"\s*$') { throw 'Missing toolchain pin' }
    $previousOffline = $env:CARGO_NET_OFFLINE
    $previousAutoInstall = $env:RUSTUP_AUTO_INSTALL
    try {
        $env:CARGO_NET_OFFLINE = 'true'
        $env:RUSTUP_AUTO_INSTALL = '0'
        Install-StudioDashboardTools -Repository $testRoot -Cargo $cargo -Toolchain $Matches[1]
    } finally {
        $env:CARGO_NET_OFFLINE = $previousOffline
        $env:RUSTUP_AUTO_INSTALL = $previousAutoInstall
    }
    $probe = Invoke-StudioSetupProcess $testRoot @($env:ComSpec,'/d','/q','/c','echo owned setup fixture')
    if ($probe -ne 'owned setup fixture') { throw 'Setup supervisor changed probe output' }
    $rejected = $false
    try { Invoke-StudioSetupProcess $testRoot @($pwsh,'-NoProfile','-NonInteractive','-Command','Start-Sleep 30') -Timeout 1 }
    catch { $rejected = $_.Exception.Message -like '*Setup process failed*' }
    if (-not $rejected) { throw 'Setup process deadline was not propagated' }
    Invoke-StudioSetupProcess $testRoot @($env:ComSpec,'/d','/q','/c','exit 4') -AllowFailure
    if ($LASTEXITCODE -ne 4) { throw 'Setup changed prerequisite checker exit status' }
    $global:LASTEXITCODE = 0
    foreach ($name in 'Cargo.lock','crates/dashboard-runner/src/lib.rs','crates/dashboard-config/tests/fixtures/v1-default.eav','target/configurator-tools/bin/dashboard-tools.exe','target/configurator-tools/bin/dashboard-tools.sha256') {
        $candidate = Join-Path $testRoot $name
        $previous = [IO.File]::ReadAllBytes($candidate)
        try {
            [IO.File]::AppendAllText($candidate, 'changed')
            $rejected = $false
            try { $unsafe = Open-StudioRunner $testRoot; $unsafe.Dispose() }
            catch { $rejected = $_.Exception.Message -like '*Stale or changed dashboard-tools*' }
            if (-not $rejected) { throw "Changed $name was accepted" }
        } finally { [IO.File]::WriteAllBytes($candidate, $previous) }
    }
    $verified = Open-StudioRunner $testRoot
    $verified.Dispose()

    $lockPath = Join-Path $testRoot 'install.lock'
    $owner = Open-StudioSetupLock $lockPath
    try {
        $rejected = $false
        try { $other = Open-StudioSetupLock $lockPath; $other.Dispose() }
        catch { $rejected = $_.Exception.Message -like '*busy*' }
        if (-not $rejected) { throw 'Concurrent setup acquired the same installation lock' }
    } finally { $owner.Dispose() }
    $retry = Open-StudioSetupLock $lockPath
    $retry.Dispose()

    # Inject an interrupted download without network or executing any release tool.
    function Receive-StudioArchive {
        param([string]$Uri, [string]$Path)
        [IO.File]::WriteAllText($Path, 'partial fixture')
        throw 'injected interrupted download'
    }
    $cache = Join-Path $testRoot 'archive.zip'
    $rejected = $false
    try { Get-StudioReleaseArchive 'invalid://test' ('0' * 64) $cache }
    catch { $rejected = $_.Exception.Message -eq 'injected interrupted download' }
    if (-not $rejected -or (Test-Path -LiteralPath $cache)) { throw 'Interrupted download published a cache entry' }
    if (@(Get-ChildItem -LiteralPath $testRoot -Filter '*.partial').Count) { throw 'Interrupted download left staging data' }

    $source = Join-Path $testRoot 'new.exe'
    $destination = Join-Path $testRoot 'installed.exe'
    [IO.File]::WriteAllText($source, 'new complete tool')
    [IO.File]::WriteAllText($destination, 'previous tool')
    # Deny delete/replacement as an executing Windows tool would; preserve old bytes.
    $held = [IO.File]::Open($destination, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        $rejected = $false
        try { Publish-StudioTool $source $destination } catch { $rejected = $true }
        if (-not $rejected -or [IO.File]::ReadAllText($destination) -ne 'previous tool') { throw 'Failed publication changed the installed tool' }
    } finally { $held.Dispose() }
    Publish-StudioTool $source $destination
    if ([IO.File]::ReadAllText($destination) -ne 'new complete tool') { throw 'Explicit publication retry failed' }
    if (@(Get-ChildItem -LiteralPath $testRoot -Filter '*.partial').Count) { throw 'Publication left staging data' }
} finally {
    $resolvedTest = [IO.Path]::GetFullPath($testRoot)
    if ([IO.Path]::GetDirectoryName($resolvedTest) -cne $temporaryRoot -or [IO.Path]::GetFileName($resolvedTest) -cnotmatch ('^' + [regex]::Escape($prefix) + '[a-z0-9]{8}\.[a-z0-9]{3}$')) { throw 'Unexpected test cleanup path' }
    Assert-StudioOrdinaryPath $resolvedTest
    Remove-Item -LiteralPath $resolvedTest -Recurse -Force
}
Write-Output 'Studio bootstrap, runner identity, process limits and cached-release checks passed.'
