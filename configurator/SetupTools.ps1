# Explicit Setup support. Dot-sourcing declares functions and performs no I/O.
# Render only fixed launcher messages and validated scalar fields. Never pass
# request data, environment dumps, paths or tool output as event text.
function Format-StudioEvent {
    param(
        [ValidateSet('INFO','OK','WARN','ERROR')][string]$Level,
        [ValidatePattern('^[a-z.-]+$')][string]$Stage,
        [long]$ElapsedMs, [string]$Message, [bool]$Color
    )
    $number = @{ INFO = 36; OK = 32; WARN = 33; ERROR = 31 }[$Level]
    $tag = if ($Color) { "`e[1;${number}m$Level`e[0m" } else { $Level }
    "$tag studio/$Stage pid=$PID +${ElapsedMs}ms $Message"
}

function Test-StudioColor {
    param([bool]$Redirected, [bool]$VirtualTerminal, [bool]$Disabled, [string]$Terminal)
    -not $Redirected -and $VirtualTerminal -and -not $Disabled -and $Terminal -ne 'dumb'
}

function Write-StudioEvent {
    param([string]$Level, [string]$Stage, [Diagnostics.Stopwatch]$Clock, [string]$Message)
    $color = Test-StudioColor ([Console]::IsErrorRedirected) $Host.UI.SupportsVirtualTerminal (Test-Path Env:NO_COLOR) $env:TERM
    [Console]::Error.WriteLine((Format-StudioEvent $Level $Stage $Clock.ElapsedMilliseconds $Message $color))
}

function Assert-StudioOrdinaryPath {
    param([string]$Path)
    if ([IO.File]::GetAttributes($Path) -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Studio installation does not support linked tool inputs or destinations.'
    }
}

# Bind the complete host workspace source set. The native checker independently
# computes these same sorted UTF-8 rows. Neither side trusts a stored file list.
function Get-StudioSourceIdentity {
    param([Parameter(Mandatory)][string]$Repository)
    $paths = [Collections.Generic.List[string]]::new()
    foreach ($name in '.cargo/config.toml','Cargo.lock','Cargo.toml','rust-toolchain.toml') { $paths.Add($name) }
    Assert-StudioOrdinaryPath (Join-Path $Repository '.cargo')
    $crates = Join-Path $Repository 'crates'
    Assert-StudioOrdinaryPath $crates
    $pending = [Collections.Generic.Queue[string]]::new()
    $entries = 0
    $pending.Enqueue($crates)
    while ($pending.Count -gt 0) {
        $folder = $pending.Dequeue()
        Assert-StudioOrdinaryPath $folder
        foreach ($path in [IO.Directory]::EnumerateFileSystemEntries($folder)) {
            if ([IO.Path]::GetFileName($path) -cin @('target','.git','__pycache__')) { continue }
            if (++$entries -gt 4096) { throw 'Studio source inventory exceeds 4096 entries.' }
            Assert-StudioOrdinaryPath $path
            if ([IO.Directory]::Exists($path)) { $pending.Enqueue($path) }
            else { $paths.Add([IO.Path]::GetRelativePath($Repository, $path).Replace('\','/')) }
        }
    }
    $paths.Sort([StringComparer]::Ordinal)
    $rows = [Text.StringBuilder]::new()
    $total = 0L
    foreach ($relative in $paths) {
        $path = Join-Path $Repository $relative
        Assert-StudioOrdinaryPath $path
        $stream = [IO.File]::Open($path, 'Open', 'Read', 'Read')
        try {
            $total += $stream.Length
            if ($stream.Length -gt 4194304 -or $total -gt 67108864) { throw 'Studio source size exceeds its bound.' }
            $hash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)).ToLowerInvariant()
            [void]$rows.Append("$hash  $relative`n")
        } finally { $stream.Dispose() }
    }
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($rows.ToString()))).ToLowerInvariant()
}

function Get-StudioExecutableHash {
    param([Parameter(Mandatory)][IO.FileStream]$Executable)
    if ($Executable.Length -le 0 -or $Executable.Length -gt 134217728) {
        throw 'Invalid dashboard-tools executable length.'
    }
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Executable)).ToLowerInvariant()
}

# Keep the executable open without write/delete sharing through invocation.
function Open-StudioRunner {
    param([Parameter(Mandatory)][string]$Repository)
    $bin = Join-Path $Repository 'target/configurator-tools/bin'
    $program = Join-Path $bin 'dashboard-tools.exe'
    $receipt = Join-Path $bin 'dashboard-tools.sha256'
    if (-not [IO.File]::Exists($program) -or -not [IO.File]::Exists($receipt)) {
        throw 'Missing dashboard-tools installation. Run configurator/Studio.ps1 -Setup explicitly.'
    }
    foreach ($path in @((Join-Path $Repository 'target'),(Join-Path $Repository 'target/configurator-tools'),$bin,$program,$receipt)) {
        Assert-StudioOrdinaryPath $path
    }
    $file = [IO.File]::Open($program, 'Open', 'Read', 'Read')
    try {
        $source = Get-StudioSourceIdentity $Repository
        $hash = Get-StudioExecutableHash $file
        $expected = "dashboard-tools-v1`n$source`n$hash`n"
        $record = [IO.File]::Open($receipt, 'Open', 'Read', 'Read')
        try {
            $bytes = [byte[]]::new($expected.Length)
            if ($record.Length -ne $bytes.Length -or $record.Read($bytes, 0, $bytes.Length) -ne $bytes.Length -or
                [Text.Encoding]::UTF8.GetString($bytes) -cne $expected) {
                throw 'Stale or changed dashboard-tools. Run configurator/Studio.ps1 -Setup explicitly.'
            }
        } finally { $record.Dispose() }
        return $file
    } catch {
        $file.Dispose()
        throw
    }
}

# Only Setup invokes Cargo to install this executable. A fresh target prevents
# timestamps in a reused build cache from selecting an old binary.
function Install-StudioDashboardTools {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Cargo,
        [Parameter(Mandatory)][ValidatePattern('^nightly-\d{4}-\d{2}-\d{2}$')][string]$Toolchain
    )
    $root = Join-Path $Repository 'target/configurator-tools'
    $bin = Join-Path $root 'bin'
    [void][IO.Directory]::CreateDirectory($bin)
    foreach ($directory in @((Join-Path $Repository 'target'),$root,$bin)) { Assert-StudioOrdinaryPath $directory }
    # The hosted checkout already uses 59 characters. MSVC could not open
    # a dashboard-helper-protocol archive with the previous 260+ character path.
    $stagingRoot = Join-Path $Repository 'target'
    $stage = Join-Path $stagingRoot ('b-' + [IO.Path]::GetRandomFileName())
    if ($stage.Length + 145 -ge 260) { throw 'MSVC build path too long. Use a shorter checkout path and rerun Setup.' }
    [void](New-Item -ItemType Directory -Path $stage -ErrorAction Stop)
    Assert-StudioOrdinaryPath $stage
    try {
        $source = Get-StudioSourceIdentity $Repository
        Invoke-StudioBootstrap -Repository $Repository -Executable $Cargo -CommandLine "+$Toolchain build --locked --package dashboard-tools --target-dir `"$stage`""
        if ($source -cne (Get-StudioSourceIdentity $Repository)) { throw 'Studio tool inputs changed during compilation.' }
        $built = Join-Path $stage 'debug/dashboard-tools.exe'
        Assert-StudioOrdinaryPath $built
        $file = [IO.File]::Open($built, 'Open', 'Read', 'Read')
        try {
            $hash = Get-StudioExecutableHash $file
            $record = Join-Path $stage 'dashboard-tools.sha256'
            [IO.File]::WriteAllText($record, "dashboard-tools-v1`n$source`n$hash`n", [Text.UTF8Encoding]::new($false))
            Publish-StudioTool $built (Join-Path $bin 'dashboard-tools.exe')
            Publish-StudioTool $record (Join-Path $bin 'dashboard-tools.sha256')
        } finally { $file.Dispose() }
        $verified = Open-StudioRunner $Repository
        $verified.Dispose()
    } finally {
        $resolvedStage = [IO.Path]::GetFullPath($stage)
        if ([IO.Path]::GetDirectoryName($resolvedStage) -cne [IO.Path]::GetFullPath($stagingRoot) -or
            [IO.Path]::GetFileName($resolvedStage) -cnotmatch '^b-[a-z0-9]{8}[.][a-z0-9]{3}$') { throw 'Unexpected bootstrap staging path.' }
        Assert-StudioOrdinaryPath $resolvedStage
        Remove-Item -LiteralPath $resolvedStage -Recurse -Force
    }
}

function Invoke-StudioSetupProcess {
    param([string]$Repository, [string[]]$Command, [int]$Timeout = 120, [switch]$Stream, [switch]$AllowFailure)
    $arguments = @('exec', '--cwd', $Repository, '--timeout', $Timeout.ToString(),
        '--stdout-limit', '8388608', '--stderr-limit', '8388608')
    if (-not $Stream) { $arguments += '--json' }
    $arguments += @('--') + $Command
    $runner = Open-StudioRunner $Repository
    try {
        & $runner.Name @arguments
        if ($LASTEXITCODE -ne 0 -and -not $AllowFailure) { throw "Setup process failed (exit $LASTEXITCODE): $([IO.Path]::GetFileName($Command[0]))" }
    } finally { $runner.Dispose() }
}

function Open-StudioSetupLock {
    param([string]$Path)
    try {
        # Keep the lock file: deleting it after close creates a pathname race.
        return [IO.File]::Open($Path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
    } catch {
        throw "Studio setup is busy or its lock is inaccessible: $Path"
    }
}

function Receive-StudioArchive {
    param([string]$Uri, [string]$Path)
    $client = [Net.Http.HttpClient]::new()
    $cancellation = [Threading.CancellationTokenSource]::new([TimeSpan]::FromSeconds(120))
    $response = $null; $inputStream = $null; $outputStream = $null
    try {
        $response = $client.GetAsync($Uri, [Net.Http.HttpCompletionOption]::ResponseHeadersRead, $cancellation.Token).GetAwaiter().GetResult()
        $response.EnsureSuccessStatusCode() | Out-Null
        if ($response.Content.Headers.ContentLength -gt 134217728) { throw 'Release archive exceeds 128 MiB bound' }
        $inputStream = $response.Content.ReadAsStreamAsync($cancellation.Token).GetAwaiter().GetResult()
        $outputStream = [IO.File]::Open($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        $buffer = [byte[]]::new(65536)
        $total = 0L
        while (($count = $inputStream.ReadAsync($buffer, 0, $buffer.Length, $cancellation.Token).GetAwaiter().GetResult()) -gt 0) {
            $total += $count
            if ($total -gt 134217728) { throw 'Release archive exceeds 128 MiB bound' }
            $outputStream.Write($buffer, 0, $count)
        }
        $outputStream.Flush($true)
    } finally {
        if ($null -ne $outputStream) { $outputStream.Dispose() }
        if ($null -ne $inputStream) { $inputStream.Dispose() }
        if ($null -ne $response) { $response.Dispose() }
        $cancellation.Dispose(); $client.Dispose()
    }
}

function Assert-StudioArchive {
    param([string]$Path, [string]$Sha256)
    if ((Get-Item -LiteralPath $Path).Length -gt 134217728 -or
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Sha256) {
        throw "Release archive hash/size mismatch: $Path. No executable was installed."
    }
}

function Get-StudioReleaseArchive {
    param([string]$Uri, [string]$Sha256, [string]$Path)
    $lock = Open-StudioSetupLock ($Path + '.lock')
    $temporary = $Path + '.' + [guid]::NewGuid().ToString('N') + '.partial'
    try {
        if (Test-Path -LiteralPath $Path -PathType Leaf) {
            Assert-StudioArchive $Path $Sha256
            return
        }
        Receive-StudioArchive $Uri $temporary
        Assert-StudioArchive $temporary $Sha256
        [IO.File]::Move($temporary, $Path)
    } finally {
        try { if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary } }
        finally { $lock.Dispose() }
    }
}

function Publish-StudioTool {
    param([string]$Source, [string]$Destination)
    $temporary = $Destination + '.' + [guid]::NewGuid().ToString('N') + '.partial'
    try {
        [IO.File]::Copy($Source, $temporary, $false)
        [IO.File]::Move($temporary, $Destination, $true)
    } finally {
        if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary }
    }
}

function Install-StudioReleaseTools {
    param([Parameter(Mandatory)][string]$Repository)
    $toolRoot = Join-Path $Repository 'target/configurator-tools'
    $bin = Join-Path $toolRoot 'bin'
    $stage = Join-Path $toolRoot ('release-staging-' + [guid]::NewGuid().ToString('N'))
    $picoBin = $bin
    foreach ($directory in @($toolRoot, $bin)) {
        [IO.Directory]::CreateDirectory($directory) | Out-Null
    }
    $installLock = Open-StudioSetupLock (Join-Path $toolRoot 'install.lock')
    try {
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    $binaryen = Join-Path $toolRoot 'binaryen-version_134.a-x86_64-windows.tar.gz'
    Get-StudioReleaseArchive -Uri 'https://github.com/WebAssembly/binaryen/releases/download/version_134.a/binaryen-version_134.a-x86_64-windows.tar.gz' -Sha256 'ef0abc38c2ff255e767709ee8796597bfb728f3eb5715eed9041b6398ac7ed16' -Path $binaryen
    # Only the named member is extracted; no archive paths are used as destinations.
    Invoke-StudioSetupProcess $Repository @('tar','-xzf',$binaryen,'-C',$stage,'binaryen-version_134.a/bin/wasm-opt.exe')
    $optimizer = Join-Path $stage 'binaryen-version_134.a/bin/wasm-opt.exe'
    $version = Invoke-StudioSetupProcess $Repository @($optimizer,'--version')
    if (($version -join "`n").Trim() -ne 'wasm-opt version 134 (version_134.a)') { throw 'Extracted Binaryen version mismatch' }

    $picotool = Join-Path $toolRoot 'picotool-2.3.1-x64-win.zip'
    Get-StudioReleaseArchive -Uri 'https://github.com/raspberrypi/pico-sdk-tools/releases/download/v2.3.1-0/picotool-2.3.1-x64-win.zip' -Sha256 '68730be0813f8f35be2cca147cf7f1572662d5dcf0f5ba468e02a6dd9e85db2b' -Path $picotool
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($picotool)
    try {
        $entry = $archive.GetEntry('picotool/picotool.exe')
        if ($null -eq $entry -or $entry.Length -gt 16777216) { throw 'Official picotool executable missing or oversized' }
        $stagedPico = Join-Path $stage 'picotool.exe'
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $stagedPico, $true)
    } finally { $archive.Dispose() }
    $version = Invoke-StudioSetupProcess $Repository @($stagedPico,'version','-s')
    if (($version -join "`n").Trim() -ne '2.3.1') { throw 'Extracted picotool version mismatch' }
    $help = Invoke-StudioSetupProcess $Repository @($stagedPico,'help','load')
    if (($help -join "`n") -notmatch '--ignore-partitions') { throw 'Official picotool load contract is unavailable' }
    # Validate both tools before publication. Each file replacement is atomic;
    # the two executable versions are not a filesystem transaction.
    Publish-StudioTool $optimizer (Join-Path $bin 'wasm-opt.exe')
    Publish-StudioTool $stagedPico (Join-Path $picoBin 'picotool.exe')
    Write-Host 'Installed SHA256-verified official Binaryen 134.a and picotool 2.3.1. No USB operation was performed.'
    } finally {
        # This exact GUID directory was created here under the checked tool root.
        try {
            $stagePath = [IO.Path]::GetFullPath($stage)
            $parentPath = [IO.Path]::GetFullPath($toolRoot).TrimEnd([IO.Path]::DirectorySeparatorChar)
            if ([IO.Path]::GetDirectoryName($stagePath) -cne $parentPath) { throw 'Unexpected setup staging path' }
            if (Test-Path -LiteralPath $stagePath) { Remove-Item -LiteralPath $stagePath -Recurse }
        }
        finally { $installLock.Dispose() }
    }
}
