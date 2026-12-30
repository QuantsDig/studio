# What a file name says about an installer of the desktop app, for the scripts that look for one (installer-check.ps1).
# Two names are in use: `QuantsDig-Setup-<YYYY.M.D.N>.exe` (scripts/make-installer.ps1: the date, a dot, the number of the
# day's tag; `-noai` after it for a build for checks; just the date when the build is not of a tag), and the name of the
# builds before it, `QuantsDigStudio_<YYYY.M.D+N>_x64-setup.exe` (`-noai-setup` for a build for checks). Both are read,
# so that a release made with the one name can be installed over a release made with the other.
# Dot-source it: `. (Join-Path $PSScriptRoot 'installer-name.ps1')`. ASCII only (Windows PowerShell 5.1 reads a file by its code page).

# The version the installer installs, in the form Windows lists it (DisplayVersion): `2026.12.24+3`, or `2026.12.24` when the
# name has no number of the day. $null when the name is not an installer's.
function Get-InstallerVersion([string]$Name) {
    $m = [regex]::Match($Name, '^QuantsDig-Setup-(\d+\.\d+\.\d+)(?:\.(\d+))?(?:-noai)?\.exe$')
    if ($m.Success) {
        if ($m.Groups[2].Success) { return $m.Groups[1].Value + '+' + $m.Groups[2].Value }
        return $m.Groups[1].Value
    }
    $m = [regex]::Match($Name, '^.+_([^_]+)_x64-(?:noai-)?setup\.exe$')
    if ($m.Success) { return $m.Groups[1].Value }
    return $null
}

# The one installer under a folder (with either name). Not one, or more than one, stops: it does not choose.
function Find-Installer([string]$Dir) {
    $found = @(Get-ChildItem -LiteralPath $Dir -Recurse -File | Where-Object { $null -ne (Get-InstallerVersion $_.Name) })
    if ($found.Count -ne 1) { throw "expected one installer under $Dir, found $($found.Count): $(($found | ForEach-Object { $_.Name }) -join ', ')" }
    return $found[0]
}
