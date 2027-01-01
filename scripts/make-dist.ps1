# Builds a dist of `qrp` on Windows from a clean checkout, as scripts/make-dist.sh does:
# `<out-dir>\quantsdig.exe` (release build), `<out-dir>\qrp.exe` (the old name), `<out-dir>\BUILD_ID` (the commit sha), `<out-dir>\web\`
# (the built screen, which the Service serves), `<out-dir>\CHANGELOG.md` (the release notes without their PR links)
# the terms of use and the data-handling documents (`LICENSE` and `PRIVACY`, from docs\legal\, scripts\legal-docs.mjs)
# and the shipped providers gmo-fx and gmo-coin (`qrp-provider-gmo-fx.exe` and `qrp-provider-gmo-coin.exe` beside `qrp.exe`,
# `plugins\gmo-fx\provider.json` and `plugins\gmo-coin\provider.json`).
# `<out-dir>\provider-kit\` is the kit for writing a provider of one's own (scripts/provider-kit.mjs).
# `<out-dir>\samples\features\` holds the Features of samples\features\ (definitions only), which
# the desktop app saves once at its first start (docs/spec/runtime.md 1.5).
# Refuses a dirty working tree and an existing out-dir. Needs node and npm.
#
#   powershell -ExecutionPolicy Bypass -File scripts\make-dist.ps1 <out-dir> [-DirectRead] [-WithDemo] [-HandedOut] [-WithoutConnectors | -ConnectorsDir <dir> [-ConnectorSources <file>]] [-PublicCommit <sha>]
#
# -PublicCommit <sha> (40 hex digits), as make-dist.sh --public-commit does: this commit is the one in the public repository, so
# the links of provider-kit\ that go outside the kit are the addresses of that commit. It must be HEAD, or the make stops at the
# start. Without it the kit names those files by their path, with no address and no commit; tags are never looked at.
#
# -DirectRead builds the command with the older direct moomoo read of an account saved before
# providers (the feature `direct-read`), as make-dist.sh --direct-read does. Without it the
# dist does not carry that read: a dist for other people is made without it.
#
# -HandedOut builds the command as the build handed out to other people (the feature `handed-out`): the features of
# docs/release/shut.json are shut unless the home names them in `open-features`; -WithDemo implies it.
#
# -WithDemo adds `<out-dir>\demo\`, the synthetic data (docs/spec/runtime.md 1.6) that a first
# `install` places under the data root, as make-dist.sh --with-demo does.
#
# -WithoutConnectors makes the dist without the shipped providers (gmo-fx, gmo-coin), as make-dist.sh
# --without-connectors does: for a tree that does not hold their sources; without the flag such a tree stops
# here. Only the flag asks for it. The dist carries `connectors-not-included.txt`, and the dist the installer is
# made from is not made with it (.github/workflows/desktop.yml and installer-check.yml stop on that file).
#
# -ConnectorsDir <dir> builds the shipped providers from the sources in <dir> (the layout of examples\:
# `<dir>\provider-gmo-fx\Cargo.toml`, `<dir>\provider-gmo-coin\Cargo.toml`) instead of from this tree, as make-dist.sh
# --connectors-dir does: for a tree that holds their declarations and not their sources. It cannot be given with
# -WithoutConnectors. Before any build it stops unless the sources are in <dir>, each declaration there (when it has one)
# is byte for byte the tree's examples\provider-<name>\provider.json, the version of each Cargo.toml is the declaration's, and
# <dir> (when it is a git checkout) has no changes. The dist then carries `connectors.json` and the make ends with
# `node scripts\dist-check.mjs check`. Without the flag none of this runs.
# A connector that is not in <dir> is built from this tree when the tree has its source (the connectors of the public part), and the
# account part of gmo-fx alone (<dir>\provider-gmo-fx\account\, no Cargo.toml) is laid over this tree's gmo-fx in a copy under target\
# (as make-dist.sh does); connectors.json says which (`origin: host-tree`, and `overlay`). A <dir> that holds none of them stops.
param([Parameter(Mandatory = $true)][string]$OutDir, [switch]$DirectRead, [switch]$WithDemo, [switch]$HandedOut, [switch]$WithoutConnectors, [string]$ConnectorsDir, [string]$ConnectorSources, [string]$PublicCommit)
$ErrorActionPreference = 'Stop'

function Invoke-Native {
    param([string]$Command, [string[]]$Arguments)
    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "make-dist: $Command $($Arguments -join ' ') failed ($LASTEXITCODE)"
    }
}

$root = (git rev-parse --show-toplevel).Trim()
if ($LASTEXITCODE -ne 0) { throw 'make-dist: not in a git checkout' }
if ($ConnectorSources -and -not $ConnectorsDir) {
    [Console]::Error.WriteLine('make-dist: -ConnectorSources goes with -ConnectorsDir')
    exit 2
}
if ($ConnectorSources -and -not (Test-Path -LiteralPath $ConnectorSources -PathType Leaf)) {
    [Console]::Error.WriteLine("make-dist: -ConnectorSources $ConnectorSources is not a file")
    exit 2
}
if ($ConnectorSources) { $ConnectorSources = (Resolve-Path -LiteralPath $ConnectorSources).ProviderPath }
if ($ConnectorsDir -and $WithoutConnectors) {
    [Console]::Error.WriteLine('make-dist: -ConnectorsDir and -WithoutConnectors cannot be given together')
    exit 2
}
if ($ConnectorsDir) {
    if (-not (Test-Path -LiteralPath $ConnectorsDir -PathType Container)) {
        [Console]::Error.WriteLine("make-dist: -ConnectorsDir $ConnectorsDir is not a directory")
        exit 2
    }
    $ConnectorsDir = (Resolve-Path -LiteralPath $ConnectorsDir).ProviderPath
}

if (git -C $root status --porcelain) {
    [Console]::Error.WriteLine('make-dist: the working tree is dirty; commit or remove the changes first')
    exit 1
}
if (Test-Path -LiteralPath $OutDir) {
    [Console]::Error.WriteLine("make-dist: $OutDir already exists")
    exit 1
}
if ($PublicCommit) {
    $headCommit = (git -C $root rev-parse HEAD).Trim()
    if ($PublicCommit -cne $headCommit) {
        [Console]::Error.WriteLine("make-dist: -PublicCommit $PublicCommit is not HEAD ($headCommit); the kit's links would point at texts that are not these")
        exit 1
    }
}

# The shipped providers: built from their sources in examples\. A tree without a source stops here (before any
# build) unless the person asked for a dist without them.
$gmo = Join-Path $root 'examples\provider-gmo-fx'
$gmoCoin = Join-Path $root 'examples\provider-gmo-coin'
# Where the sources are: this tree's examples\ (the declarations are always the tree's). With -ConnectorsDir, a connector whose
# source (<dir>\provider-<name>\Cargo.toml) is in that directory is built from there; one that is not in it is built from this
# tree when the tree has its source (a connector of the public part), and the account part of gmo-fx alone
# (<dir>\provider-gmo-fx\account\, no Cargo.toml) is laid over this tree's gmo-fx in a copy under target\.
# A directory that holds none of them stops (it is not the one that was meant), and so does a connector that is in neither.
$gmoSrc = $gmo
$gmoCoinSrc = $gmoCoin
$gmoFrom = 'tree'
$coinFrom = 'tree'
if ($ConnectorsDir) {
    $dirGmo = Join-Path $ConnectorsDir 'provider-gmo-fx'
    $dirCoin = Join-Path $ConnectorsDir 'provider-gmo-coin'
    if (Test-Path -LiteralPath (Join-Path $dirGmo 'Cargo.toml')) {
        $gmoSrc = $dirGmo
        $gmoFrom = 'dir'
    } elseif ((Test-Path -LiteralPath (Join-Path $dirGmo 'account') -PathType Container) -and (Test-Path -LiteralPath (Join-Path $gmo 'Cargo.toml'))) {
        if (Test-Path -LiteralPath (Join-Path $gmo 'account')) {
            [Console]::Error.WriteLine("make-dist: the account part of gmo-fx is in this tree (examples\provider-gmo-fx\account) and in ${ConnectorsDir}: it is in one of them")
            exit 1
        }
        # A half is told by the directory's own path, before anything is copied.
        $dirAccount = Join-Path $dirGmo 'account'
        if (-not (Test-Path -LiteralPath (Join-Path $dirAccount 'mod.rs')) -or -not (Test-Path -LiteralPath (Join-Path $dirAccount 'provider.json'))) {
            [Console]::Error.WriteLine("make-dist: the account part of gmo-fx ($dirAccount) needs both mod.rs and provider.json")
            exit 1
        }
        # The copy is rebuilt each time (its target\ stays, so that the build is not made again from nothing).
        $overlay = Join-Path $root 'target\make-dist-gmo-fx'
        New-Item -ItemType Directory -Force -Path $overlay | Out-Null
        foreach ($stale in @('src', 'account')) {
            $old = Join-Path $overlay $stale
            if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Recurse -Force }
        }
        Copy-Item -LiteralPath (Join-Path $gmo 'Cargo.toml'), (Join-Path $gmo 'Cargo.lock') -Destination $overlay
        Copy-Item -LiteralPath (Join-Path $gmo 'src') -Destination (Join-Path $overlay 'src') -Recurse
        Copy-Item -LiteralPath (Join-Path $dirGmo 'account') -Destination (Join-Path $overlay 'account') -Recurse
        $gmoSrc = $overlay
        $gmoFrom = 'overlay'
    }
    if (Test-Path -LiteralPath (Join-Path $dirCoin 'Cargo.toml')) {
        $gmoCoinSrc = $dirCoin
        $coinFrom = 'dir'
    }
    # A folder of a connector that holds nothing of it is not a connector left to the tree: it stops (it was meant to hold one).
    foreach ($left in @(@('gmo-fx', $dirGmo), @('gmo-coin', $dirCoin))) {
        $leftName, $leftDir = $left
        $hasAccount = ($leftName -eq 'gmo-fx') -and (Test-Path -LiteralPath (Join-Path $leftDir 'account') -PathType Container)
        if ((Test-Path -LiteralPath $leftDir -PathType Container) -and -not (Test-Path -LiteralPath (Join-Path $leftDir 'Cargo.toml')) -and -not $hasAccount) {
            [Console]::Error.WriteLine("make-dist: $leftDir holds neither its source (Cargo.toml) nor, for gmo-fx, its account part (account\); give it one, or take the folder away to build the connector from this tree.")
            exit 1
        }
    }
    if ($gmoFrom -eq 'tree' -and $coinFrom -eq 'tree' -and -not (Test-Path -LiteralPath $dirGmo -PathType Container) -and -not (Test-Path -LiteralPath $dirCoin -PathType Container)) {
        [Console]::Error.WriteLine("make-dist: $ConnectorsDir holds none of the connectors (provider-<name>\Cargo.toml, or provider-gmo-fx\account); a dist of the sources of this tree is made without the flag.")
        exit 1
    }
    if ($gmoFrom -eq 'tree') { [Console]::Error.WriteLine("make-dist: gmo-fx: built from this tree (not in $ConnectorsDir)") }
    if ($gmoFrom -eq 'overlay') { [Console]::Error.WriteLine("make-dist: gmo-fx: built from this tree with its account part from $ConnectorsDir") }
    if ($coinFrom -eq 'tree') { [Console]::Error.WriteLine("make-dist: gmo-coin: built from this tree (not in $ConnectorsDir)") }
}
$absent = @()
if (-not (Test-Path -LiteralPath (Join-Path $gmoSrc 'Cargo.toml'))) { $absent += 'gmo-fx' }
if (-not (Test-Path -LiteralPath (Join-Path $gmoCoinSrc 'Cargo.toml'))) { $absent += 'gmo-coin' }
if ($absent.Count -gt 0 -and $ConnectorsDir) {
    [Console]::Error.WriteLine("make-dist: the source of the connector(s) $($absent -join ', ') is not in $ConnectorsDir (provider-<name>\Cargo.toml) nor in this tree.")
    exit 1
}
if ($absent.Count -gt 0 -and -not $WithoutConnectors) {
    [Console]::Error.WriteLine("make-dist: the source of the connector(s) $($absent -join ', ') is not in this tree (examples\provider-<name>\Cargo.toml).")
    [Console]::Error.WriteLine("make-dist: to make a dist without the connectors on purpose, say so: make-dist.ps1 $OutDir -WithoutConnectors")
    exit 1
}
# The account part of gmo-fx (account\: reads the account, places orders; it is not in the public tree). Where the source has
# it, the dist is built with it (--features account) and carries ITS declaration (account\provider.json: it asks for the key);
# where it has not, the dist carries the public part and the tree's declaration (no key). As make-dist.sh: the program and the
# declaration come from the same choice, and a half or a pair that disagrees stops here.
$gmoFeatures = @()
$gmoDeclared = Join-Path $gmo 'provider.json'
if ($absent.Count -eq 0) {
    $accountDir = Join-Path $gmoSrc 'account'
    if (Test-Path -LiteralPath $accountDir) {
        if (-not (Test-Path -LiteralPath (Join-Path $accountDir 'mod.rs')) -or -not (Test-Path -LiteralPath (Join-Path $accountDir 'provider.json'))) {
            [Console]::Error.WriteLine("make-dist: the account part of gmo-fx ($accountDir) needs both mod.rs and provider.json")
            exit 1
        }
        $gmoFeatures = @('--features', 'account')
        $gmoDeclared = Join-Path $accountDir 'provider.json'
    }
    if (Test-Path -LiteralPath $gmoDeclared) {
        $asksForKey = (Get-Content -LiteralPath $gmoDeclared -Raw -Encoding UTF8) -match '"params"'
        if ($gmoFeatures.Count -gt 0 -and -not $asksForKey) {
            [Console]::Error.WriteLine("make-dist: gmo-fx is built with its account part but $gmoDeclared asks for no key (no params)")
            exit 1
        }
        if ($gmoFeatures.Count -eq 0 -and $asksForKey) {
            [Console]::Error.WriteLine("make-dist: gmo-fx is built without its account part but $gmoDeclared asks for a key (params)")
            exit 1
        }
    }
}
# With -ConnectorsDir: what the sources have to agree with, before anything is built.
if ($ConnectorsDir) {
    foreach ($name in @('gmo-fx', 'gmo-coin')) {
        $declared = Join-Path $root "examples\provider-$name\provider.json"
        if (-not (Test-Path -LiteralPath $declared)) {
            [Console]::Error.WriteLine("make-dist: the declaration examples\provider-$name\provider.json is not in this tree")
            exit 1
        }
        $theirs = Join-Path $ConnectorsDir "provider-$name\provider.json"
        if ((Test-Path -LiteralPath $theirs) -and ((Get-FileHash -LiteralPath $declared -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $theirs -Algorithm SHA256).Hash)) {
            [Console]::Error.WriteLine("make-dist: $theirs is not the declaration of this tree (examples\provider-$name\provider.json)")
            exit 1
        }
        $shipped = if ($name -eq 'gmo-fx') { $gmoDeclared } else { $declared }
        $declaredVersion = [string](Get-Content -LiteralPath $shipped -Raw -Encoding UTF8 | ConvertFrom-Json).version
        $cargoVersion = ''
        $srcDir = if ($name -eq 'gmo-fx') { $gmoSrc } else { $gmoCoinSrc }
        $package = [regex]::Match((Get-Content -LiteralPath (Join-Path $srcDir 'Cargo.toml') -Raw -Encoding UTF8), '(?ms)^\[package\][^\r\n]*\r?\n(.*?)(?=^\[|\z)')
        if ($package.Success) {
            $found = [regex]::Match($package.Groups[1].Value, '(?m)^version\s*=\s*"([^"]*)"')
            if ($found.Success) { $cargoVersion = $found.Groups[1].Value }
        }
        if (-not $declaredVersion -or $declaredVersion -ne $cargoVersion) {
            [Console]::Error.WriteLine("make-dist: ${name}: the version of $(Join-Path $srcDir 'Cargo.toml') ($(if ($cargoVersion) { $cargoVersion } else { 'none' })) is not the declaration's ($(if ($declaredVersion) { $declaredVersion } else { 'none' }))")
            exit 1
        }
    }
    # git writes to stderr when the directory is no checkout: that is not an error here.
    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $null = git -C $ConnectorsDir rev-parse --show-toplevel 2>&1
    $isCheckout = ($LASTEXITCODE -eq 0)
    $changes = if ($isCheckout) { git -C $ConnectorsDir status --porcelain -- . } else { $null }
    $ErrorActionPreference = $previousPreference
    if ($changes) {
        [Console]::Error.WriteLine("make-dist: $ConnectorsDir has changes; commit or remove them first")
        exit 1
    }
}
# What the dist does not carry (empty: all carried).
$notIncluded = if ($WithoutConnectors) { 'gmo-fx, gmo-coin' } else { '' }

$buildId = (git -C $root rev-parse HEAD).Trim()
# As make-dist.sh: the dependencies' source paths under the builder's home are written as /cargo/…
# and /home/… in the binary (the later flag wins). Either variable replaces a cargo config's `rustflags`.
$us = [string][char]0x1f
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$flags = @()
if ($env:CARGO_ENCODED_RUSTFLAGS) {
    $flags += $env:CARGO_ENCODED_RUSTFLAGS
} elseif ($env:RUSTFLAGS) {
    $flags += @($env:RUSTFLAGS -split ' +' | Where-Object { $_ })
}
$flags += "--remap-path-prefix=$($env:USERPROFILE)=/home"
$flags += "--remap-path-prefix=$cargoHome=/cargo"
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join $us
# -HandedOut (which -WithDemo, the dist for other people, implies) keeps the features of docs/release/shut.json shut
# (the feature `handed-out`, as make-dist.sh --handed-out does).
$featureList = @()
if ($DirectRead) { $featureList += 'direct-read' }
if ($HandedOut -or $WithDemo) { $featureList += 'handed-out' }
$features = if ($featureList.Count -gt 0) { @('--features', ($featureList -join ',')) } else { @() }
Invoke-Native cargo (@('build', '--release', '--locked', '-p', 'qrp-cli') + $features + @('--manifest-path', (Join-Path $root 'Cargo.toml')))
if (-not $notIncluded) {
    Invoke-Native cargo (@('build', '--release', '--locked') + $gmoFeatures + @('--manifest-path', (Join-Path $gmoSrc 'Cargo.toml')))
    Invoke-Native cargo @('build', '--release', '--locked', '--manifest-path', (Join-Path $gmoCoinSrc 'Cargo.toml'))
}
$frontend = Join-Path $root 'frontend'
$built = Join-Path $frontend 'dist'
if (Test-Path -LiteralPath $built) { Remove-Item -LiteralPath $built -Recurse -Force }
Invoke-Native npm @('ci', '--prefix', $frontend, '--no-audit', '--no-fund')
Invoke-Native npm @('run', '--prefix', $frontend, 'build')

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$OutDir = (New-Item -ItemType Directory -Path $OutDir).FullName
Copy-Item -LiteralPath (Join-Path $target 'release\quantsdig.exe') -Destination (Join-Path $OutDir 'quantsdig.exe')
# The command's old name: a small program that runs quantsdig.exe beside it.
Copy-Item -LiteralPath (Join-Path $target 'release\qrp.exe') -Destination (Join-Path $OutDir 'qrp.exe')
Copy-Item -LiteralPath $built -Destination (Join-Path $OutDir 'web') -Recurse
if (-not $notIncluded) {
    $gmoTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $gmoSrc 'target' }
    Copy-Item -LiteralPath (Join-Path $gmoTarget 'release\qrp-provider-gmo-fx.exe') -Destination (Join-Path $OutDir 'qrp-provider-gmo-fx.exe')
    $plugin = New-Item -ItemType Directory -Path (Join-Path $OutDir 'plugins\gmo-fx')
    Copy-Item -LiteralPath $gmoDeclared -Destination (Join-Path $plugin.FullName 'provider.json')
    $gmoCoinTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $gmoCoinSrc 'target' }
    Copy-Item -LiteralPath (Join-Path $gmoCoinTarget 'release\qrp-provider-gmo-coin.exe') -Destination (Join-Path $OutDir 'qrp-provider-gmo-coin.exe')
    $pluginCoin = New-Item -ItemType Directory -Path (Join-Path $OutDir 'plugins\gmo-coin')
    Copy-Item -LiteralPath (Join-Path $gmoCoin 'provider.json') -Destination (Join-Path $pluginCoin.FullName 'provider.json')
} else {
    # One line, LF, no BOM, as make-dist.sh writes it.
    [IO.File]::WriteAllText((Join-Path $OutDir 'connectors-not-included.txt'), "connectors not included: $notIncluded`n")
}
# Without the PR links: they carry the repository's address, and a dist goes outside it.
Invoke-Native node @((Join-Path $root 'scripts\release-notes.mjs'), 'changelog', '--no-pr-links', '--out', (Join-Path $OutDir 'CHANGELOG.md'))
# The licences of what the binaries and the screen are built from (after the builds: the
# crates' sources and frontend\node_modules are read).
$noticeArgs = @((Join-Path $root 'scripts\third-party-notices.mjs'), '--out', (Join-Path $OutDir 'THIRD-PARTY-NOTICES.txt'))
if ($notIncluded) { $noticeArgs += '--without-connectors' }
if ($ConnectorsDir) { $noticeArgs += @('--connectors-dir', $ConnectorsDir, '--connector-source', "gmo-fx=$gmoSrc", '--connector-source', "gmo-coin=$gmoCoinSrc") }
Invoke-Native node $noticeArgs
# How to write a provider of one's own, for the person and their AI (docs/provider-guide/README.md 8).
$kitArgs = @((Join-Path $root 'scripts\provider-kit.mjs'), 'build', '--out', (Join-Path $OutDir 'provider-kit'))
if ($PublicCommit) { $kitArgs += @('--public-commit', $PublicCommit) }
Invoke-Native node $kitArgs
# The terms of use (LICENSE) and the data-handling document (PRIVACY) made from docs\legal\terms.md and privacy.md,
# directly under the root as the notices are;
# the desktop app bundles this dist, so they reach its installer too. A dist without them stops here.
Invoke-Native node @((Join-Path $root 'scripts\legal-docs.mjs'), 'copy', $OutDir)
Invoke-Native node @((Join-Path $root 'scripts\legal-docs.mjs'), 'check', $OutDir)
# The Features a distribution carries (runtime.md 1.5): the definitions of samples\features\,
# saved by the desktop app at its first start. The sample Strategies are not carried.
$sampleFeatures = @(Get-ChildItem -LiteralPath (Join-Path $root 'samples\features') -Filter '*.json' -File -ErrorAction SilentlyContinue)
if ($sampleFeatures.Count -gt 0) {
    $samples = New-Item -ItemType Directory -Path (Join-Path $OutDir 'samples\features')
    foreach ($file in $sampleFeatures) {
        Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $samples.FullName $file.Name)
    }
}
if ($WithDemo) {
    # The Data Plane the dist's `install` places (runtime.md 1.6), in the format of this build.
    Invoke-Native cargo @('run', '--release', '--locked', '-p', 'qrp-data', '--example', 'make_demo', '--manifest-path', (Join-Path $root 'Cargo.toml'), '--', (Join-Path $OutDir 'demo'))
}
# One line, LF, no BOM: the same bytes as make-dist.sh writes.
[IO.File]::WriteAllText((Join-Path $OutDir 'BUILD_ID'), "$buildId`n")
if ($ConnectorsDir) {
    # What the dist carries of the connectors, written down (connectors.json) and checked against the dist itself.
    $recordArgs = @((Join-Path $root 'scripts\dist-check.mjs'), 'record', $OutDir, '--host-build', $buildId, '--connectors-dir', $ConnectorsDir)
    if ($gmoFrom -ne 'dir') { $recordArgs += @('--from-tree', "gmo-fx=$gmoSrc") }
    if ($coinFrom -ne 'dir') { $recordArgs += @('--from-tree', "gmo-coin=$gmoCoinSrc") }
    if ($gmoFrom -eq 'overlay') { $recordArgs += @('--overlay', "gmo-fx=$(Join-Path $ConnectorsDir 'provider-gmo-fx')") }
    if ($ConnectorSources) { $recordArgs += @('--sources', $ConnectorSources) }
    Invoke-Native node $recordArgs
    $checkArgs = @((Join-Path $root 'scripts\dist-check.mjs'), 'check', $OutDir, '--require', 'gmo-fx,gmo-coin', '--build-id', $buildId)
    if ($ConnectorSources) { $checkArgs += '--require-sources' }
    Invoke-Native node $checkArgs
}
Write-Output "make-dist: $OutDir (build $buildId)"
if ($notIncluded) { [Console]::Error.WriteLine("make-dist: connectors not included: $notIncluded (made with -WithoutConnectors; not for the installer)") }
