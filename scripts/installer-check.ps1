# Installs a build of the Windows installer over a released one and over itself, pressing what a
# person would press, and checks what is left (workflow `installer-check`, docs/release/README.md).
# Expects the two installers under installers\previous and installers\new, writes out\results.txt
# and screenshots under out\. It installs, uninstalls and deletes the app's data, so it runs only
# on a disposable GitHub-hosted runner.
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'for a GitHub-hosted runner only' }
# The folders of the app's data are named after its identifier (an earlier build of the app may have had another, found by
# the shape `io.github.<owner>.<ending>`, desktop/src-tauri/src/home.rs): none may be here before the run.
$identifier = (Get-Content -Raw -Encoding UTF8 (Join-Path $PSScriptRoot '..\desktop\src-tauri\tauri.conf.json') | ConvertFrom-Json).identifier
if (-not $identifier) { throw 'no identifier in tauri.conf.json' }
foreach ($used in @(Get-ChildItem $env:LOCALAPPDATA -Directory -Filter 'io.github.*' -ErrorAction SilentlyContinue)) {
  throw "this machine already has $($used.Name)"
}
New-Item -ItemType Directory -Force out | Out-Null
$out = (Resolve-Path out).Path
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")] public static extern bool PostMessage(System.IntPtr h,uint m,System.IntPtr w,System.IntPtr l);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr h);
[DllImport("user32.dll")] public static extern System.IntPtr SendMessage(System.IntPtr h,uint m,System.IntPtr w,System.IntPtr l);
[DllImport("user32.dll")] public static extern void mouse_event(uint f,uint x,uint y,uint d,System.UIntPtr e);
[DllImport("user32.dll")] public static extern System.IntPtr GetDlgItem(System.IntPtr h,int id);
[DllImport("user32.dll")] public static extern bool IsWindowEnabled(System.IntPtr h);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
'@
try {
  Add-Type -AssemblyName UIAutomationClientsideProviders
  $providers = [AppDomain]::CurrentDomain.GetAssemblies() | Where-Object { $_.GetName().Name -eq 'UIAutomationClientsideProviders' } | Select-Object -First 1
  [System.Windows.Automation.ClientSettings]::RegisterClientSideProviderAssembly($providers.GetName())
} catch { Write-Host "client-side providers not registered: $($_.Exception.Message)" }

$script:n = 0
$script:failed = 0
function Note($text) { Write-Host "RESULT: $text"; Add-Content "$out\results.txt" $text -Encoding utf8 }
function Check($label, [bool]$ok) { if (-not $ok) { $script:failed++ }; Note "  $(if ($ok) { 'PASS' } else { 'FAIL' }): $label" }
function Shot($name) {
  $script:n++
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $bmp.Save(('{0}\{1:d2}-{2}.png' -f $out, $script:n, $name)); $g.Dispose(); $bmp.Dispose()
}
function Status($path) {
  try { return [int](Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:8100$path" -TimeoutSec 5).StatusCode }
  catch { if ($_.Exception.Response) { return [int]$_.Exception.Response.StatusCode } else { return 0 } }
}
function Get-Api($path) { Invoke-RestMethod -TimeoutSec 20 "http://127.0.0.1:8100$path" }
function Wait-Up { for ($i = 0; $i -lt 90; $i++) { if ((Status '/api/health') -eq 200) { return $true }; Start-Sleep 2 }; return $false }
function Listed { @(Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq 'Quants Dig Studio' } | ForEach-Object DisplayVersion) -join ', ' }

$newFile = Get-ChildItem installers\new -Filter *setup.exe -Recurse | Select-Object -First 1
$releasedFile = Get-ChildItem installers\previous -Filter *setup.exe -Recurse | Select-Object -First 1
if (-not $newFile -or -not $releasedFile) { throw 'an installer is missing under installers\' }
$new = $newFile.FullName
$released = $releasedFile.FullName
$newVersion = [regex]::Match($newFile.Name, '_([^_]+)_x64-.*setup\.exe$').Groups[1].Value
$dir = "$env:LOCALAPPDATA\Quants Dig Studio"
$exe = "$dir\quantsdig-desktop.exe"
$identifierRoot = "$env:LOCALAPPDATA\$identifier"
# The folder that holds the home the app uses: its own, or the one an earlier build of the app made (the home stays where
# it is on an update). The one folder of the data that has a home.
function Home-Root {
  $found = @(Get-ChildItem $env:LOCALAPPDATA -Directory -Filter 'io.github.*' -ErrorAction SilentlyContinue | Where-Object { Test-Path "$($_.FullName)\home" })
  if ($found.Count -ne 1) { throw "expected one data folder with a home, found $($found.Count)" }
  $found[0].FullName
}

$auto = [System.Windows.Automation.AutomationElement]
$scope = [System.Windows.Automation.TreeScope]
$true_ = [System.Windows.Automation.Condition]::TrueCondition
function Top-Windows { $auto::RootElement.FindAll($scope::Children, $true_) }
function Wizard-Windows { @(Top-Windows | Where-Object { $_.Current.Name -match 'Quants Dig Studio.*(セットアップ|アンインストール|Setup|Uninstall)|(セットアップ|アンインストール|Setup|Uninstall).*Quants Dig Studio' }) }
function Elements($w) { try { @($w.FindAll($scope::Descendants, $true_)) } catch { @() } }
function Page-Text($w) { (@(Elements $w | ForEach-Object { $_.Current.Name } | Where-Object { $_ }) -join ' | ') -replace '\s+', ' ' }
function Button($w, $id) {
  $h = [W.U]::GetDlgItem([IntPtr]$w.Current.NativeWindowHandle, $id)
  if ($h -eq [IntPtr]::Zero -or -not [W.U]::IsWindowVisible($h)) { return $null }
  [pscustomobject]@{ Handle = $h; Enabled = [W.U]::IsWindowEnabled($h) }
}
function Is-Checked($el) { [int][W.U]::SendMessage([IntPtr]$el.Current.NativeWindowHandle, 0xF0, [IntPtr]::Zero, [IntPtr]::Zero) -eq 1 }
function Click-At($el) {
  $r = $el.Current.BoundingRectangle
  [W.U]::SetCursorPos([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2)) | Out-Null
  Start-Sleep -Milliseconds 300
  [W.U]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); [W.U]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
}
# Watches for windows of an uninstaller for a while (the reinstall page runs one with ExecWait).
function Watch($label, [int]$ms) {
  $end = (Get-Date).AddMilliseconds($ms)
  while ((Get-Date) -lt $end) {
    foreach ($p in Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match '^(uninstall|Un_)' }) { $script:unProcess = $true }
    foreach ($w in Wizard-Windows) {
      if ($w.Current.Name -match 'アンインストール|Uninstall') {
        $t = Page-Text $w
        if ($t -and $script:unSeen -notcontains $t) { $script:unSeen += $t; Note "  ${label}: UNINSTALLER WINDOW '$($w.Current.Name)': $t"; Shot "$label-uninstaller" }
        if ($t -match 'アプリケーションデータ|application data') { $script:unBox = $true }
      }
    }
    Start-Sleep -Milliseconds 150
  }
}
# Walks the installer pressing only what is already chosen (the default path); the run box stays as it is.
function Walk-Default($label, [bool]$ack = $false) {
  $script:unSeen = @(); $script:unProcess = $false; $script:unBox = $false
  $pages = @(); $pressed = ''
  $w = $null
  for ($i = 0; $i -lt 40 -and -not $w; $i++) { Start-Sleep 1; $w = Wizard-Windows | Where-Object { $_.Current.Name -notmatch 'アンインストール|Uninstall' } | Select-Object -First 1 }
  if (-not $w) { Shot "$label-no-window"; throw "${label}: no installer window appeared" }
  for ($step = 0; $step -lt 45; $step++) {
    Watch $label 2000
    if ($ack) {
      foreach ($m in @(Wizard-Windows | Where-Object { (Page-Text $_) -match '動作中です' })) {
        $btn = @(Elements $m | Where-Object { $_.Current.Name -eq 'OK' }) | Select-Object -First 1
        if ($btn) {
          Note "  ${label}: clicking OK of the running-app message with the mouse"
          [W.U]::SetForegroundWindow([IntPtr]$m.Current.NativeWindowHandle) | Out-Null
          Click-At $btn
          Start-Sleep 3
        }
      }
    }
    $all_w = Wizard-Windows
    $w = $all_w | Where-Object { $_.Current.Name -notmatch 'アンインストール|Uninstall' } | Select-Object -First 1
    if (-not $w) { if ($all_w.Count) { continue }; break }
    $text = Page-Text $w
    if (-not $text) { continue }
    if ($pages -notcontains $text) {
      $pages += $text
      $short = $text; if ($short.Length -gt 420) { $short = $short.Substring(0, 420) + '...' }
      Note "  $label page: $short"
      $radios = @(Elements $w | Where-Object { $_.Current.ControlType.ProgrammaticName -match 'RadioButton' })
      foreach ($r in $radios) { Note "    radio '$($r.Current.Name)' chosen=$(Is-Checked $r)" }
      Shot "$label-page"
    }
    $next = Button $w 1
    if ($next -and $next.Enabled) {
      [W.U]::SetForegroundWindow([IntPtr]$w.Current.NativeWindowHandle) | Out-Null
      if ($text -eq $pressed) { Click-At ($auto::FromHandle($next.Handle)) } else { [W.U]::PostMessage($next.Handle, 0xF5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
      $pressed = $text
    }
  }
  Check "${label}: the installer finished by its default buttons (and OK on the running-app message)" (-not (Wizard-Windows).Count)
  if ((Wizard-Windows).Count) { Shot "$label-stuck"; Get-Process *setup*, Un_*, uninstall -ErrorAction SilentlyContinue | Stop-Process -Force }
  return ,$pages
}
function Quit-App {
  if (Test-Path $exe) { Start-Process $exe -ArgumentList '--quit' }
  for ($i = 0; $i -lt 30; $i++) { Start-Sleep 1; if ((Status '/api/health') -eq 0) { break } }
  Get-Process quantsdig-desktop, quantsdig, msedgewebview2 -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
  Start-Sleep 3
}
function Agree {
  $c = Get-Api '/api/consent'
  if ($c.needed) {
    $agree = @($c.documents | ForEach-Object { @{ document = $_.id; version = $_.version } })
    Invoke-RestMethod -Method Post -ContentType 'application/json' -Body (ConvertTo-Json -InputObject @{ agree = $agree } -Depth 4 -Compress) 'http://127.0.0.1:8100/api/consent' | Out-Null
  }
}
# What a person would miss. consent.json is not part of it: an installer of a newer version writes it.
function Data-State {
  $names = (@((Get-Api '/api/strategies').strategies | ForEach-Object { "$($_.strategy_id):$($_.versions[-1].name)" })) -join ','
  $s = (Get-Api '/api/setup').settings
  "strategies=$names; budget=$($s.target_gross_budget_jpy); withholding=$($s.withholding_tax); marker=$(Test-Path "$(Home-Root)\home\data\keep-marker.txt")"
}
# Installs $installer silently, leaves a Strategy, a setting and a file of its own in the home.
function With-Data($label, $installer) {
  Start-Process $installer -ArgumentList '/S' -Wait; Start-Sleep 2
  Start-Process $exe
  if (-not (Wait-Up)) { throw 'the app did not come up after the silent install' }
  Start-Sleep 3
  Agree
  $strategy = @{ human_confirmed = $true; name = 'carry-over'; description = 'made before the install'
    script = "import primary jquants.equity.daily as s`nentry(s.adj_close > rolling_mean(s.adj_close, 5))`nexit(s.adj_close < rolling_mean(s.adj_close, 5))`n" }
  Invoke-RestMethod -Method Post -ContentType 'application/json; charset=utf-8' -Body (ConvertTo-Json $strategy -Compress) 'http://127.0.0.1:8100/api/strategies' | Out-Null
  $settings = @{ human_confirmed = $true; budget_follows_cash = $true; minimum_purchasable_lots = 1; target_gross_budget_jpy = 1234567; withholding_tax = $false }
  Invoke-RestMethod -Method Put -ContentType 'application/json' -Body (ConvertTo-Json $settings -Compress) 'http://127.0.0.1:8100/api/setup/settings' | Out-Null
  $script:rootBefore = Home-Root
  Set-Content "$script:rootBefore\home\data\keep-marker.txt" 'must survive'
  $script:versionBefore = "$(Listed)"
  $script:before = Data-State
  Note "  ${label}: installed $script:versionBefore; before: $script:before"
}
function After($label) {
  $up = Wait-Up
  if (-not $up) { Note "  ${label}: the finish page did not start the app; starting it"; Start-Process $exe; $up = Wait-Up }
  Start-Sleep 5; Shot "$label-app"
  Agree
  $after = Data-State
  Note "  ${label}: installed $(Listed); build $((Get-Api '/api/health').build_id); after: $after"
  Check "(3) ${label}: the data is as before" ($after -eq $script:before)
  # The home stays where it was: no data is moved or copied. A first install of this build keeps it under the identifier.
  $root = Home-Root
  Check "(7) ${label}: the home is where it was before the install ($script:rootBefore)" ($root -eq $script:rootBefore)
  if ($root -ne $identifierRoot) {
    # The app wrote down where its home is, for the uninstaller: the folder it used, with no line end.
    $record = "$identifierRoot\home-in-place"
    Check "(8) ${label}: the app wrote down the name of the folder its home is in" ((Test-Path $record) -and ((Get-Content -Raw -Encoding UTF8 $record) -eq (Split-Path -Leaf $root)))
  } else {
    Check "(8) ${label}: no record of a home in place when the home is its own" (-not (Test-Path "$identifierRoot\home-in-place"))
  }
  Check "(4) ${label}: the installed version is $newVersion" ("$(Listed)" -eq $newVersion)
  # The installer is made from a dist with the connectors (scripts/make-dist.ps1 -WithoutConnectors leaves this file in the dist).
  Check "(5) ${label}: the installed dist is not one made without the connectors" (-not (Test-Path "$dir\dist\connectors-not-included.txt"))
  # What (5) does not see: the connectors are there, each with its program and a declaration of its own name and a version.
  $missing = @()
  foreach ($c in 'gmo-fx', 'gmo-coin') {
    $program = Get-Item -LiteralPath "$dir\dist\qrp-provider-$c.exe" -ErrorAction SilentlyContinue
    if (-not $program -or $program.Length -eq 0) { $missing += "$c (program)"; continue }
    try {
      $declaration = Get-Content -LiteralPath "$dir\dist\plugins\$c\provider.json" -Raw -Encoding UTF8 | ConvertFrom-Json
      if ($declaration.name -ne $c -or -not $declaration.version) { $missing += "$c (declaration)" }
    } catch { $missing += "$c (declaration)" }
  }
  Check "(6) ${label}: the installed dist carries the connectors gmo-fx and gmo-coin (program and declaration)$(if ($missing) { ': missing ' + ($missing -join ', ') })" (-not $missing)
}
function Judge($label, $pages, [bool]$namesVersion) {
  $all = $pages -join ' || '
  if ($namesVersion) {
    $m = [regex]::Match($all, '[^|]{0,60}バージョン[^|]{0,60}')
    Note "  ${label}: version sentence: $($m.Value)"
    Check "(1) ${label}: the installed version is named by its number" ($m.Value -match [regex]::Escape($script:versionBefore) -and $m.Value -notmatch 'バージョン\s*旧|不明')
  }
  Note "  ${label}: uninstaller window seen=$($script:unSeen.Count -gt 0); uninstaller process seen=$script:unProcess; data checkbox seen=$script:unBox"
  Check "(2) ${label}: no uninstaller page asks anything, and no box to delete the data" (-not $script:unBox -and -not ($script:unSeen | Where-Object { $_ -match 'アンインストールの確認|次へ|アンインストール\(' }))
}
function Reset-Machine {
  Quit-App
  if (Test-Path "$dir\uninstall.exe") { Start-Process "$dir\uninstall.exe" -ArgumentList '/S', "_?=$dir" -Wait; Start-Sleep 2 }
  Get-ChildItem $env:LOCALAPPDATA -Directory -Filter 'io.github.*' -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
}
function Section($name, [scriptblock]$body) {
  Note $name
  try { & $body }
  catch { $script:failed++; Note "  STOPPED: $($_.Exception.Message) @ $($_.InvocationInfo.ScriptLineNumber)"; Shot 'stopped'; Get-Process *setup*, Un_*, uninstall -ErrorAction SilentlyContinue | Stop-Process -Force }
}

Note "previous: $($releasedFile.Name); under test: $($newFile.Name)"

Section '[0] the artifact' {
  Check '(0) the name of the installer has no space' ($newFile.Name -notmatch '\s')
  $sums = Get-ChildItem installers\new -Filter SHA256SUMS.txt -Recurse | Select-Object -First 1
  Check '(0) SHA256SUMS.txt is in the artifact' ([bool]$sums)
  if ($sums) {
    $hash = (Get-FileHash $new -Algorithm SHA256).Hash
    Check '(0) SHA256SUMS.txt has the hash of the installer' ([bool](Select-String -Path $sums.FullName -SimpleMatch $hash))
  }
}
Section '[A] the previous version with the app running, then this installer' {
  Reset-Machine
  With-Data 'A' $released
  Start-Process $new
  $pages = Walk-Default 'A' $true
  Judge 'A' $pages $true
  After 'A'
}
Section '[B] the previous version with the app closed, then this installer' {
  Reset-Machine
  With-Data 'B' $released
  Quit-App
  Start-Process $new
  $pages = Walk-Default 'B' $true
  Judge 'B' $pages $true
  After 'B'
}
Section '[C] this installer again over itself, the app running' {
  Reset-Machine
  With-Data 'C' $new
  Start-Process $new
  $pages = Walk-Default 'C' $true
  Judge 'C' $pages $false
  After 'C'
}

Note "checks failed: $script:failed"
if ($script:failed) { exit 1 }
