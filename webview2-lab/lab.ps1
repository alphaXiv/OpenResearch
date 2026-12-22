param([Parameter(Mandatory)][string]$Scenario, [switch]$AsUser)
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
$Lab = 'C:\lab'
$Probe = "$Lab\probe\webview2-lab.exe"
$Id = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
$Views = [ordered]@{
  'HKLM32' = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate'
  'HKLM64' = 'HKLM:\SOFTWARE\Microsoft\EdgeUpdate'
  'HKCU'   = 'HKCU:\Software\Microsoft\EdgeUpdate'
}
$Machine = $Views['HKLM32']
if ($env:USERNAME -eq 'labuser' -or [Environment]::UserName -eq 'labuser') {
  $own = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)").ProfileImagePath
  $env:USERPROFILE = $own; $env:USERNAME = 'labuser'; $env:LOCALAPPDATA = "$own\AppData\Local"; $env:APPDATA = "$own\AppData\Roaming"; $env:TEMP = $env:TMP = "$own\AppData\Local\Temp"; $env:HOMEPATH = $own.Substring(2)
  New-Item -ItemType Directory -Force $env:TEMP | Out-Null
}
$Runtime = "${env:ProgramFiles(x86)}\Microsoft\EdgeWebView\Application"
$env:ORX_TELEMETRY_ENV = 'off'
$env:ORX_APP_NO_TELEMETRY = '1'
$env:ORX_NO_UPDATE_CHECK = '1'
New-Item -ItemType Directory -Force $Lab, "$Lab\shots", "$Lab\get", "$Lab\udf" | Out-Null

Add-Type @'
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class Win {
  delegate bool Each(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each f, IntPtr p);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr w, Each f, IntPtr p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  static string Text(IntPtr h) { var s = new StringBuilder(4000); GetWindowText(h, s, 4000); return s.ToString(); }
  static string Class(IntPtr h) { var s = new StringBuilder(300); GetClassName(h, s, 300); return s.ToString(); }
  public static List<string> Of(uint wanted, bool close) {
    var found = new List<string>();
    EnumWindows((h, p) => { uint pid; GetWindowThreadProcessId(h, out pid);
      if (pid == wanted && IsWindowVisible(h) && Text(h) != "") {
        var line = "class=" + Class(h) + " title=\"" + Text(h) + "\"";
        EnumChildWindows(h, (c, q) => { var t = Text(c); if (t != "") line += " | " + Class(c) + ": " + t; return true; }, IntPtr.Zero);
        found.Add(line);
        if (close && Text(h) != "") PostMessage(h, 0x0010, IntPtr.Zero, IntPtr.Zero);
      } return true; }, IntPtr.Zero);
    return found;
  }
}
'@

function Say($text) { Write-Host $text }
function Section($text) { Write-Host "`n===== $text =====" }
function Value($key, $name) { (Get-ItemProperty -Path $key -Name $name -ErrorAction SilentlyContinue).$name }

function State {
  foreach ($view in $Views.Keys) {
    $clients = "$($Views[$view])\Clients\$Id"; $client = "$($Views[$view])\ClientState\$Id"
    $pv = if (Test-Path $clients) { "'" + (Value $clients 'pv') + "'" } else { 'no key' }
    $dir = Value $client 'EBWebView'
    $files = if ($dir) { "folder=$(Test-Path $dir) dll=$(Test-Path "$dir\EBWebView\x64\EmbeddedBrowserWebView.dll") exe=$(Test-Path "$dir\msedgewebview2.exe")" } else { '' }
    $state = if (Test-Path $client) { "EBWebView='$dir' $files pv='$(Value $client 'pv')'" } else { 'no key' }
    Say "STATE $view Clients.pv=$pv | ClientState $state"
  }
  foreach ($root in 'HKLM:\SOFTWARE\WOW6432Node', 'HKLM:\SOFTWARE', 'HKCU:\Software') {
    $entry = "$root\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft EdgeWebView"
    if (Test-Path $entry) { Say "STATE uninstall $root version=$(Value $entry 'DisplayVersion') NoRemove=$(Value $entry 'NoRemove') NoRepair=$(Value $entry 'NoRepair') SystemComponent=$(Value $entry 'SystemComponent') Uninstall=$(Value $entry 'UninstallString') Modify=$(Value $entry 'ModifyPath')" }
  }
  foreach ($dir in $Runtime, "$env:LOCALAPPDATA\Microsoft\EdgeWebView\Application") {
    Say "STATE dir $dir => $((Get-ChildItem $dir -ErrorAction SilentlyContinue).Name -join ', ')"
  }
}

function OurCheck {
  $good = { param($v) $v -and $v -ne '0.0.0.0' }
  $found = (& $good (Value "$Machine\Clients\$Id" 'pv')) -or (& $good (Value "$($Views['HKCU'])\Clients\$Id" 'pv'))
  Say "OURCHECK installer's WebView2Installed => $found"
}

function RunProbe($mode, [string[]]$more = @(), [int]$limit = 30) {
  $udf = "$Lab\udf\$([guid]::NewGuid().ToString('N'))"
  $all = @($mode, '--timeout', $limit)
  if ($more -notcontains '--udf' -and $mode -ne 'wry') { $all += @('--udf', $udf) }
  $out = & $Probe @all @more 2>&1 | Out-String
  Say ("  " + $out.Trim() + " [exit $LASTEXITCODE]")
}
function Probes { OurCheck; RunProbe version; RunProbe env; RunProbe controller; RunProbe wry }

function Shot($name) {
  try {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    [System.Drawing.Graphics]::FromImage($bmp).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $bmp.Save("$Lab\shots\$Scenario-$name.png")
  } catch { Say "  no screenshot: $_" }
}

function Get-Tool($name) {
  $links = @{
    'bootstrapper.exe' = 'https://go.microsoft.com/fwlink/p/?LinkId=2124703'
    'standalone-x64.exe' = 'https://go.microsoft.com/fwlink/?linkid=2124701'
    'standalone-x86.exe' = 'https://go.microsoft.com/fwlink/?linkid=2099617'
    'standalone-arm64.exe' = 'https://go.microsoft.com/fwlink/?linkid=2099616'
    'OpenResearch-Setup.exe' = 'https://github.com/alphaXiv/OpenResearch/releases/download/v0.2.32/OpenResearch-Setup.exe'
    'orx.zip' = 'https://github.com/alphaXiv/OpenResearch/releases/download/v0.2.32/openresearch-cli-x86_64-pc-windows-msvc.zip'
  }
  $path = "$Lab\get\$name"
  if (!(Test-Path $path)) {
    & curl.exe -sSL --retry 3 -o $path -w "  GET $name status=%{http_code} bytes=%{size_download} seconds=%{time_total}`n" $links[$name] | Write-Host
    if ($name -like '*.exe') { $s = Get-AuthenticodeSignature $path; Say "  SIGNED $name $($s.Status) by $($s.SignerCertificate.Subject)" }
  }
  $path
}

function RunExe($label, $path, $arguments, [int]$limit = 420) {
  $begun = Get-Date
  $p = Start-Process -FilePath $path -ArgumentList $arguments -PassThru -WindowStyle Hidden
  $null = $p.Handle
  if (!$p.WaitForExit($limit * 1000)) { Say "RUN $label [$arguments] TIMED OUT after $limit s"; Shot "$label-timeout"; Stop-Process $p -Force; return }
  Say ("RUN {0} [{1}] exit={2} (0x{2:X8}) seconds={3:N0}" -f $label, $arguments, $p.ExitCode, ((Get-Date) - $begun).TotalSeconds)
  foreach ($view in 'HKLM32', 'HKCU') {
    $key = "$($Views[$view])\ClientState\$Id"
    if (Test-Path $key) { $v = Get-ItemProperty $key; Say "  LAST $view result=$($v.LastInstallerResult) error=$($v.LastInstallerError) extra=$($v.LastInstallerExtraCode1)" }
  }
}
function Bootstrap { RunExe 'bootstrapper' (Get-Tool 'bootstrapper.exe') '/silent /install' }
function Standalone { RunExe 'standalone' (Get-Tool 'standalone-x64.exe') '/silent /install' }

function Repair {
  $line = Value 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft EdgeWebView' 'ModifyPath'
  if (!$line) { $line = '"C:\Program Files (x86)\Microsoft\EdgeUpdate\MicrosoftEdgeUpdate.exe" /install appguid={F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}&appname=Microsoft%20Edge%20WebView&needsadmin=true&repairtype=windowsonlinerepair /installsource offline'; Say 'REPAIR not registered, using the usual line' }
  $null = $line -match '^"([^"]+)" (.*)$'; $before = Get-Date
  RunExe 'registered-repair' $Matches[1] $Matches[2]
  while ((Get-Process MicrosoftEdgeUpdate, setup -ErrorAction SilentlyContinue | Where-Object StartTime -gt $before) -and ((Get-Date) - $before).TotalSeconds -lt 240) { Start-Sleep 2 }
  Say "  settled after $([int]((Get-Date) - $before).TotalSeconds) s"; Shot 'repair'
}

function StopWebView { Get-Process msedgewebview2, orx, OpenResearch -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep 2 }
function HideFiles {
  StopWebView
  $script:Version = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf
  if (Test-Path "$Lab\kept-$Version") { Remove-Item -Recurse -Force "$Lab\kept-$Version" }
  Move-Item "$Runtime\$Version" "$Lab\kept-$Version" -ErrorAction SilentlyContinue
  if (Test-Path "$Runtime\$Version\EBWebView") {
    foreach ($turn in 1..5) {
      $holders = Get-Process | Where-Object { $_.Modules.FileName -like "$Runtime\*" }
      Say "  files in use by: $(($holders.Name | Sort-Object -Unique) -join ', ')"; $holders | Stop-Process -Force -ErrorAction SilentlyContinue
      Start-Sleep -Milliseconds 300; Move-Item "$Runtime\$Version" "$Lab\kept-$Version" -ErrorAction SilentlyContinue
      if (!(Test-Path "$Runtime\$Version\EBWebView")) { break }
    }
  }
  if (Test-Path "$Runtime\$Version\EBWebView") { Say 'BREAK FAILED, files still there' }
  Say "BREAK moved the files of $Version away; registry untouched"
}
function BackFiles { StopWebView; if (Test-Path "$Runtime\$Version") { Remove-Item -Recurse -Force "$Runtime\$Version" }; Move-Item "$Lab\kept-$Version" "$Runtime\$Version" }

function InstallApp {
  RunExe 'OpenResearch-Setup' (Get-Tool 'OpenResearch-Setup.exe') "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=$Lab\setup.log"
  Get-Content "$Lab\setup.log" -ErrorAction SilentlyContinue | Select-String -Pattern 'webview|message box|exit code|needs the Microsoft' -Context 0,3 | ForEach-Object { Say "  SETUPLOG $_" }
  Say "  installed: $((Get-ChildItem "$env:LOCALAPPDATA\Programs\OpenResearch" -ErrorAction SilentlyContinue).Name -join ', ')"
}
function RunApp($name, [int]$wait = 40, [string]$exe = "$env:LOCALAPPDATA\Programs\OpenResearch\orx.exe", [switch]$Keep) {
  $p = Start-Process $exe -ArgumentList 'app' -PassThru -WindowStyle Hidden -RedirectStandardError "$Lab\app-$name.err" -RedirectStandardOutput "$Lab\app-$name.out"
  $null = $p.Handle; $until = (Get-Date).AddSeconds($wait); $seen = @()
  while ((Get-Date) -lt $until -and !$p.HasExited) {
    $seen = [Win]::Of($p.Id, $false); if ($seen.Count) { break }; Start-Sleep -Milliseconds 300
  }
  Start-Sleep 3; $seen = [Win]::Of($p.Id, $false)
  if ($p.HasExited) { Say "APP $name exited code=$($p.ExitCode)" }
  foreach ($line in $seen) { Say "APP $name window: $line" }
  if (!$seen.Count -and !$p.HasExited) { Say "APP $name shows no window after $wait s" }
  $servers = Get-CimInstance Win32_Process -Filter "Name='orx.exe'" | ForEach-Object { "$($_.ProcessId):$($_.CommandLine)" }
  Say "APP $name orx processes while showing: $($servers -join ' ; ')"
  Shot "app-$name"
  if ($Keep) { return $p }
  $null = [Win]::Of($p.Id, $true)
  if (!$p.WaitForExit(30000)) { Say "APP $name did not exit in 30 s after its window was closed" } else { Say "APP $name closed, exit code=$($p.ExitCode)" }
  Start-Sleep 5
  $left = Get-CimInstance Win32_Process -Filter "Name='orx.exe'" | ForEach-Object { "$($_.ProcessId):$($_.CommandLine)" }
  Say "APP $name orx processes 5 s after closing: $(if ($left) { $left -join ' ; ' } else { 'none' })"
  Get-Content "$Lab\app-$name.err" -ErrorAction SilentlyContinue | Select-Object -Last 6 | ForEach-Object { Say "  stderr: $_" }
  StopWebView
}
function UpdateLog([int]$lines = 40) {
  $log = 'C:\ProgramData\Microsoft\EdgeUpdate\Log\MicrosoftEdgeUpdate.log'
  if (Test-Path $log) { Get-Content $log -Tail 4000 | Select-String '0x8|noupdate|up-to-date|error|InstallerResult|DllEntry' | Where-Object Line -notmatch 'EdgePreview' | Select-Object -Last $lines | ForEach-Object { Say "  UPDLOG $($_.Line)" } }
}

. "$PSScriptRoot\scenarios.ps1"
Say "HOST $((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version) arch=$env:PROCESSOR_ARCHITECTURE elevated=$(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')) EnableLUA=$(Value 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' 'EnableLUA') session=$((Get-Process -Id $PID).SessionId)"
& "Scenario-$Scenario"
exit 0
