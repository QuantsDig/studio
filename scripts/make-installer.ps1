# Builds the Windows installer of the desktop app from the checkout it is run in, in one run, by the steps that
# .github/workflows/desktop.yml takes (and that workflow calls this script, so there is one way): the dist the app
# bundles (scripts\make-dist.ps1 -HandedOut), its demo and its notices, the app's checks (-Checks), the installer (Tauri,
# NSIS, not signed unless -Sign), the installer's name, SHA256SUMS.txt, and the ledger's line of the build.
#
#   powershell -ExecutionPolicy Bypass -File scripts\make-installer.ps1 [-Version <v>] [-Ai key|off] [-Sign] [-Checks]
#                                                                       [-ConnectorsDir <dir> [-ConnectorSources <file>]] [-Ledger <file>]
#                                                                       [-PublicCommit <sha>]
#
# Without -ConnectorsDir the dist is made from this tree alone, as before: scripts\make-dist.ps1 desktop\dist -HandedOut. A
# dist that says `connectors-not-included.txt` is not bundled.
#
# -ConnectorsDir <dir> [-ConnectorSources <file>] hands the folder of the connectors' sources (and the ledger of where they
# come from) to make-dist.ps1, which builds them from there and ends with `dist-check`. This script then requires that the
# dist carries `connectors.json`, makes the app's notices from the same sources (not from the tree's examples\), and checks
# the dist again once the demo and the notices are in it, before the installer is made from it.
#
# -PublicCommit <sha> (40 hex digits) is handed to make-dist.ps1 as it is: this commit is the one in the public repository, so the
# links of the dist's provider-kit\ that go outside the kit are the addresses of that commit (it must be HEAD; make-dist stops
# at its start if it is not). Without it the kit names those files by their path, with no address and no commit. Pass it when the
# candidate is built (docs/release/README.md), not afterwards: a rebuild changes the installer's bytes.
#
# -Ledger <file> is the ledger of what has been handed out (docs/release/README.md). Before the installer is built, the dist
# is held to it (`dist-check check --ledger`, kind handed-out, os windows, the tree of this commit): the same BUILD_ID from
# another tree, or a BUILD_ID that is not a commit, stops here and not after the build. The line the ledger would get is
# written beside the installer in every case, as `ledger-entry.json` (installer's sha256 and the tree of the commit in it);
# this script does not append it: a line goes in when the thing is handed out.
#
# -Version is the app's version (the tag's `YYYY.M.D+N`, or the day of the last commit, UTC, when it is not given: what the
# workflow names a build that is not of a tag). -Ai off puts `-noai` in the installer's name (a build for checks only). -Sign also makes
# the signed update files; it needs TAURI_SIGNING_PRIVATE_KEY (and its password) in the environment.
#
# Output: desktop\src-tauri\target\release\bundle\nsis\ holds the installer, SHA256SUMS.txt and ledger-entry.json.
# Refuses a dirty working tree (make-dist does). Needs git, node, npm, cargo and the toolchain of rust-toolchain.toml.
param(
    [string]$Version,
    [ValidateSet('key', 'off')][string]$Ai = 'key',
    [switch]$Sign,
    [switch]$Checks,
    [string]$ConnectorsDir,
    [string]$ConnectorSources,
    [string]$Ledger,
    [string]$PublicCommit
)
$ErrorActionPreference = 'Stop'

function Invoke-Native {
    param([string]$Command, [string[]]$Arguments)
    # A native program's lines on stderr (a progress line) are not errors: only its exit code is.
    $before = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $Command @Arguments
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $before
    }
    if ($code -ne 0) { throw "make-installer: $Command $($Arguments -join ' ') failed ($code)" }
}

function Stop-Run([string]$Message, [int]$Code = 1) {
    [Console]::Error.WriteLine("make-installer: $Message")
    exit $Code
}

$root = (git -C $PSScriptRoot rev-parse --show-toplevel).Trim()
if ($LASTEXITCODE -ne 0) { Stop-Run 'not in a git checkout' }
if ($ConnectorSources -and -not $ConnectorsDir) { Stop-Run '-ConnectorSources goes with -ConnectorsDir' 2 }
if ($ConnectorsDir) {
    if (-not (Test-Path -LiteralPath $ConnectorsDir -PathType Container)) { Stop-Run "-ConnectorsDir $ConnectorsDir is not a directory" 2 }
    $ConnectorsDir = (Resolve-Path -LiteralPath $ConnectorsDir).ProviderPath
}
if ($ConnectorSources) {
    if (-not (Test-Path -LiteralPath $ConnectorSources -PathType Leaf)) { Stop-Run "-ConnectorSources $ConnectorSources is not a file" 2 }
    $ConnectorSources = (Resolve-Path -LiteralPath $ConnectorSources).ProviderPath
}
if ($Ledger) {
    if (-not (Test-Path -LiteralPath $Ledger -PathType Leaf)) { Stop-Run "-Ledger $Ledger is not a file" 2 }
    $Ledger = (Resolve-Path -LiteralPath $Ledger).ProviderPath
}
if ($Sign -and -not $env:TAURI_SIGNING_PRIVATE_KEY) { Stop-Run '-Sign was asked, but TAURI_SIGNING_PRIVATE_KEY is empty' 2 }
Set-Location -LiteralPath $root

$distCheck = Join-Path (Join-Path $root 'scripts') 'dist-check.mjs'
$dist = Join-Path (Join-Path $root 'desktop') 'dist'
$bundle = Join-Path $root 'desktop/src-tauri/target/release/bundle/nsis'

# --- the dist the app bundles ---------------------------------------------------------------------------------------
# make-dist refuses a dist that is already there.
if (Test-Path -LiteralPath $dist) { Remove-Item -LiteralPath $dist -Recurse -Force }
$makeDist = @{ OutDir = $dist; HandedOut = $true }
if ($ConnectorsDir) { $makeDist.ConnectorsDir = $ConnectorsDir }
if ($ConnectorSources) { $makeDist.ConnectorSources = $ConnectorSources }
if ($PublicCommit) { $makeDist.PublicCommit = $PublicCommit }
$global:LASTEXITCODE = 0
& (Join-Path (Join-Path $root 'scripts') 'make-dist.ps1') @makeDist
if ($LASTEXITCODE -ne 0) { Stop-Run "make-dist.ps1 failed ($LASTEXITCODE)" $LASTEXITCODE }
if (-not (Test-Path -LiteralPath (Join-Path $dist 'BUILD_ID'))) { Stop-Run "make-dist.ps1 left no dist at $dist" }
# The installer carries the connectors: a dist made without them (make-dist.ps1 -WithoutConnectors) is not bundled.
if (Test-Path -LiteralPath (Join-Path $dist 'connectors-not-included.txt')) {
    Stop-Run 'the dist lacks the connectors (connectors-not-included.txt); the installer is not made from it'
}
$buildId = ([IO.File]::ReadAllText((Join-Path $dist 'BUILD_ID'))).Trim()
# With a folder of connectors, the dist says what it carries of them and where from (connectors.json): the installer is not made
# from one that does not.
if ($ConnectorsDir -and -not (Test-Path -LiteralPath (Join-Path $dist 'connectors.json'))) {
    Stop-Run 'the connectors were handed over (-ConnectorsDir), and the dist has no connectors.json; the installer is not made from it'
}

# The synthetic demo a distribution carries (runtime.md 1.6): the check below sees it.
Invoke-Native cargo @('run', '--release', '--locked', '-p', 'qrp-data', '--example', 'make_demo', '--', (Join-Path $dist 'demo'))

# The dist's notices again, with what the app's window is built from (Tauri) as well. With a folder of connectors the crates of
# the connectors are read from where make-dist built them, as make-dist reads them.
function Get-ConnectorSource([string]$Name) {
    $own = Join-Path $ConnectorsDir "provider-$Name"
    if (Test-Path -LiteralPath (Join-Path $own 'Cargo.toml')) { return $own }
    $tree = Join-Path (Join-Path $root 'examples') "provider-$Name"
    # The account part of gmo-fx alone (no Cargo.toml in the folder): make-dist laid it over a copy of this tree's gmo-fx.
    if ($Name -eq 'gmo-fx' -and (Test-Path -LiteralPath (Join-Path $own 'account') -PathType Container) -and (Test-Path -LiteralPath (Join-Path $tree 'Cargo.toml'))) {
        return (Join-Path (Join-Path $root 'target') 'make-dist-gmo-fx')
    }
    return $tree
}
$notices = @((Join-Path (Join-Path $root 'scripts') 'third-party-notices.mjs'), '--out', (Join-Path $dist 'THIRD-PARTY-NOTICES.txt'), '--desktop')
if ($ConnectorsDir) {
    $notices += @('--connectors-dir', $ConnectorsDir, '--connector-source', "gmo-fx=$(Get-ConnectorSource 'gmo-fx')", '--connector-source', "gmo-coin=$(Get-ConnectorSource 'gmo-coin')")
}
Invoke-Native node $notices

# The dist as it will be bundled, held to what it says it carries (the check make-dist made, again: the demo and the notices are
# in it now).
if ($ConnectorsDir) {
    $again = @($distCheck, 'check', $dist, '--require', 'gmo-fx,gmo-coin', '--build-id', $buildId)
    if ($ConnectorSources) { $again += '--require-sources' }
    Invoke-Native node $again
}

# --- the same commit, the same tree: what the ledger is held to ---------------------------------------------------
$hostTree = (git -C $root rev-parse 'HEAD^{tree}').Trim()
if ($LASTEXITCODE -ne 0 -or $hostTree -notmatch '^[0-9a-f]{40}$') { Stop-Run 'the tree of HEAD is not known' }
if ($Ledger) {
    # Before the installer: a BUILD_ID the ledger has from another tree is not worth 16 minutes of a build.
    Invoke-Native node @($distCheck, 'check', $dist, '--ledger', $Ledger, '--kind', 'handed-out', '--os', 'windows', '--host-tree', $hostTree, '--repo', $root)
}

# --- the app's paths, the app's checks --------------------------------------------------------------------------
# As make-dist does for quantsdig.exe: the dependencies' source paths in quantsdig-desktop.exe are written as /cargo/... and
# /home/... A path with a space cannot be written in RUSTFLAGS: then the paths stay, and the line says so.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
if ($env:RUSTFLAGS -and $env:RUSTFLAGS -match 'remap-path-prefix') {
    # Already asked for (a workflow that sets it): left as it is.
} elseif ($env:USERPROFILE -match '\s' -or $cargoHome -match '\s') {
    [Console]::Error.WriteLine("make-installer: a path with a space ($($env:USERPROFILE), $cargoHome) cannot be remapped in RUSTFLAGS: quantsdig-desktop.exe will carry its source paths")
} else {
    $env:RUSTFLAGS = (@($env:RUSTFLAGS, "--remap-path-prefix=$($env:USERPROFILE)=/home", "--remap-path-prefix=$cargoHome=/cargo") | Where-Object { $_ }) -join ' '
}
if ($Checks) {
    Push-Location (Join-Path $root 'desktop/src-tauri')
    try {
        Invoke-Native cargo @('fmt', '--check')
        Invoke-Native cargo @('clippy', '--all-targets', '--locked', '--', '-D', 'warnings')
        Invoke-Native cargo @('test', '--locked')
    } finally {
        Pop-Location
    }
}

# --- the installer ---------------------------------------------------------------------------------------------------
if (-not $Version) {
    $day = [DateTimeOffset]::FromUnixTimeSeconds([long](git -C $root show -s --format=%ct HEAD)).UtcDateTime
    $Version = '{0}.{1}.{2}' -f $day.Year, $day.Month, $day.Day
}
# The installer is named from it (below): stop before the installer is built, not after it, for a character a file name should not have.
if ($Version -notmatch '^[0-9A-Za-z._+-]+$') { Stop-Run "-Version has a character a file name should not have: $Version" 2 }
Write-Host "make-installer: app version $Version, screen AI: $Ai, signed update files: $([bool]$Sign), connectors: $(if ($ConnectorsDir) { 'handed over' } else { 'this tree' })"
# With -Sign, the config also asks for the update files (the installer's .sig), which need the signing key.
$config = @{ version = $Version }
if ($Sign) { $config.bundle = @{ createUpdaterArtifacts = $true } }
[IO.File]::WriteAllText((Join-Path $root 'desktop/version.json'), ($config | ConvertTo-Json -Depth 5 -Compress))
# An installer left in bundle/nsis would be taken for this build's (and its stale .sig with it). Clear it first.
if (Test-Path -LiteralPath $bundle) { Remove-Item -LiteralPath $bundle -Recurse -Force }
Push-Location (Join-Path $root 'desktop')
try {
    Invoke-Native npm @('ci', '--no-audit', '--no-fund')
    Invoke-Native npx @('tauri', 'build', '--ci', '--config', 'version.json')
} finally {
    Pop-Location
}

# The installer is named once, here, as it is called where it is put and in every list that names it (SHA256SUMS.txt, the
# download page, latest.json, the ledger's line): `QuantsDig-Setup-<version>.exe`, the version as the tag has it (`YYYY.M.D.N`:
# the `+` of the app's version `YYYY.M.D+N` is written as a dot; a `+` and a space are what a file's address carries worst).
# Nothing is renamed when it is put. A build without the screen's AI (-Ai off) is a build for checks, and must not be taken for
# the one that is handed out when they are put side by side: its installer is `QuantsDig-Setup-<version>-noai.exe`. The
# signature is of the file's bytes, so the .sig stays valid under the new name (renamed with it).
$installers = @(Get-ChildItem -LiteralPath $bundle -Filter '*-setup.exe')
if ($installers.Count -ne 1) { throw "expected one installer in $bundle, found $($installers.Count)" }
$installer = $installers[0]
$newName = 'QuantsDig-Setup-' + ($Version -replace '\+', '.') + $(if ($Ai -ne 'key') { '-noai' } else { '' }) + '.exe'
$sig = "$($installer.FullName).sig"
Rename-Item -LiteralPath $installer.FullName -NewName $newName
if (Test-Path -LiteralPath $sig) { Rename-Item -LiteralPath $sig -NewName "$newName.sig" }
$installerPath = Join-Path $bundle $newName
Write-Host "make-installer: installer $newName"

$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $installerPath).Hash.ToLower()
[IO.File]::WriteAllText((Join-Path $bundle 'SHA256SUMS.txt'), "$hash  $newName`n")
Write-Host "make-installer: installer sha256 $hash"

# --- the ledger's line --------------------------------------------------------------------------------------------
$entryArgs = @('--kind', 'handed-out', '--os', 'windows', '--host-tree', $hostTree, '--repo', $root, '--artifact', "installer=$installerPath")
if ($Ledger) {
    # The same check again with the installer in it: it only adds notes (the same BUILD_ID handed out with another installer).
    Invoke-Native node (@($distCheck, 'check', $dist, '--ledger', $Ledger) + $entryArgs)
}
$line = (node $distCheck entry $dist @entryArgs | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or -not $line) { throw 'make-installer: dist-check entry gave no line' }
[IO.File]::WriteAllText((Join-Path $bundle 'ledger-entry.json'), "$line`n")
Write-Host "make-installer: ledger line (not appended): $line"
Write-Host "make-installer: $bundle (build $buildId, tree $hostTree)"
$global:LASTEXITCODE = 0
