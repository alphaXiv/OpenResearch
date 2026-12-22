function Scenario-baseline {
  Section 'healthy runner'; State; Probes
  Get-ChildItem "$Machine\ClientState\$Id" -ErrorAction SilentlyContinue | ForEach-Object { Say $_.Name }
  Get-ItemProperty "$Machine\Clients\$Id", "$Machine\ClientState\$Id" | Format-List * | Out-String | Write-Host
  Section 'timing, warm'; 1..3 | ForEach-Object { RunProbe version; RunProbe env; RunProbe controller }
  Section 'the shipped app'; InstallApp; RunApp healthy
  Section 'installers on a healthy runtime'; Bootstrap; Standalone; State
}
function Scenario-issue_bootstrapper {
  State; HideFiles; State; Probes
  Section 'the shipped app in this state'; InstallApp; RunApp broken
  Section 'bootstrapper'; Bootstrap; State; Probes; UpdateLog
  Section 'then standalone'; Standalone; State; Probes
  Section 'then delete Clients key and bootstrapper'; Remove-Item "$Machine\Clients\$Id" -Recurse; State; Bootstrap; State; Probes; RunApp repaired
}
function Scenario-issue_standalone {
  HideFiles; State; Probes
  Section 'standalone'; Standalone; State; Probes; UpdateLog
  Section 'then delete Clients key and standalone'; Remove-Item "$Machine\Clients\$Id" -Recurse -ErrorAction SilentlyContinue; Standalone; State; Probes
}
function Scenario-issue_whole_folder {
  StopWebView; $script:Version = 'all'; Move-Item (Split-Path $Runtime) "$Lab\kept-all"; State; Probes
  Section 'bootstrapper'; Bootstrap; State; Probes
  Section 'delete only the pv value, bootstrapper'; Remove-ItemProperty "$Machine\Clients\$Id" pv -ErrorAction SilentlyContinue; Bootstrap; State; Probes
}
function Scenario-issue_pv_zero {
  HideFiles; Set-ItemProperty "$Machine\Clients\$Id" pv '0.0.0.0'; State; OurCheck
  Section 'bootstrapper with pv 0.0.0.0'; Bootstrap; State; Probes
}
function Scenario-issue_edge_setup {
  $entry = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft EdgeWebView'
  $line = Value $entry 'UninstallString'; HideFiles; Say "registered uninstall: $line ; its program exists: $(Test-Path "$Runtime\$Version\Installer\setup.exe")"
  $setup = Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\*\Installer\setup.exe" | Select-Object -First 1
  Section "Edge's own setup.exe uninstalling WebView2: $setup"
  RunExe 'edge-setup' $setup.FullName '--uninstall --msedgewebview --system-level --force-uninstall --verbose-logging'; State
  Bootstrap; State; Probes
}
function Scenario-repair_commands {
  $setup = "$Lab\setup-copy\setup.exe"; State
  $v = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf
  Copy-Item "$Runtime\$v\Installer" "$Lab\setup-copy" -Recurse
  Section 'registered repair on a healthy runtime'
  $modify = Value 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Microsoft EdgeWebView' 'ModifyPath'; Say "ModifyPath=$modify"
  Section 'files gone but the installer folder left behind'
  StopWebView; Get-ChildItem "$Runtime\$v" -Exclude Installer | Remove-Item -Recurse -Force; State; Probes
  RunExe 'setup-repair' "$Runtime\$v\Installer\setup.exe" '--msedgewebview --system-level --repair --verbose-logging' 120; State; RunProbe controller
  Bootstrap; State; RunProbe controller
}
function Scenario-registry_ebwebview_missing {
  Remove-ItemProperty "$Machine\ClientState\$Id" EBWebView; Say 'BREAK removed ClientState EBWebView; files and Clients pv untouched'; State; Probes
  Section 'the shipped app'; InstallApp; RunApp ebwebview
  Section 'bootstrapper'; Bootstrap; State; Probes
  Section 'delete Clients key, bootstrapper'; Remove-Item "$Machine\Clients\$Id" -Recurse -ErrorAction SilentlyContinue; Bootstrap; State; Probes
}
function Scenario-registry_clients_missing {
  Remove-Item "$Machine\Clients\$Id" -Recurse; Say 'BREAK removed Clients key; files and ClientState untouched'; State; Probes
  Section 'our installer runs the bootstrapper for a working runtime'; InstallApp; State; Probes
}
function Scenario-registry_pv_values {
  $good = Value "$Machine\Clients\$Id" 'pv'
  foreach ($pv in '0.0.0.0', '', 'garbage', '1.2', '999.0.0.0') { Section "pv '$pv'"; Set-ItemProperty "$Machine\Clients\$Id" pv $pv; State; OurCheck; RunProbe version; RunProbe controller }
  Set-ItemProperty "$Machine\Clients\$Id" pv $good
  $dir = Value "$Machine\ClientState\$Id" 'EBWebView'
  foreach ($path in '', 'garbage', 'C:\nowhere\143.0.1.1', (Split-Path $dir), "$dir\") { Section "EBWebView '$path'"; Set-ItemProperty "$Machine\ClientState\$Id" EBWebView $path; OurCheck; RunProbe version; RunProbe controller }
}
function Scenario-registry_mixed {
  $user = $Views['HKCU']; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; $v = Split-Path $dir -Leaf
  function Fake($root, $pv, $path) { New-Item -Force "$root\Clients\$Id", "$root\ClientState\$Id" | Out-Null; Set-ItemProperty "$root\Clients\$Id" pv $pv; Set-ItemProperty "$root\ClientState\$Id" EBWebView $path }
  Section 'machine good, user stale'; Fake $user '123.0.2420.97' 'C:\nowhere\123.0.2420.97'; State; Probes
  Section 'machine good, user stale and claiming newer'; Fake $user '999.0.0.0' 'C:\nowhere\999.0.0.0'; State; Probes
  Section 'machine stale, user good'; StopWebView
  New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\Microsoft\EdgeWebView\Application" | Out-Null
  Copy-Item "$Runtime\$v" "$env:LOCALAPPDATA\Microsoft\EdgeWebView\Application\$v" -Recurse
  HideFiles; Fake $user $v "$env:LOCALAPPDATA\Microsoft\EdgeWebView\Application\$v"; State; Probes
  Section 'both stale'; Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Microsoft\EdgeWebView\Application\$v"; State; Probes; Bootstrap; State; Probes
  Section 'both stale, only the machine key deleted'; Remove-Item "$Machine\Clients\$Id" -Recurse; Bootstrap; State; Probes
}
function Scenario-files_damaged {
  $dir = Value "$Machine\ClientState\$Id" 'EBWebView'
  $cases = @('EBWebView\x64\EmbeddedBrowserWebView.dll', 'msedgewebview2.exe', 'msedge.dll', 'icudtl.dat', 'resources.pak', 'msedge_elf.dll')
  foreach ($file in $cases) {
    foreach ($kind in 'missing', 'empty', 'truncated') {
      if ($kind -eq 'empty' -and $file -notmatch 'dll$|exe$') { continue }
      Section "$file $kind"; StopWebView
      $path = "$dir\$file"; if (!(Test-Path $path)) { Say '  not in this runtime'; continue }
      Move-Item $path "$Lab\one-file" -Force
      if ($kind -eq 'empty') { New-Item $path -ItemType File | Out-Null }
      if ($kind -eq 'truncated') { $in = [IO.File]::OpenRead("$Lab\one-file"); $out = [IO.File]::Create($path); $buf = [byte[]]::new([Math]::Min(65536, [int]($in.Length / 2))); $n = $in.Read($buf, 0, $buf.Length); $out.Write($buf, 0, $n); $in.Close(); $out.Close() }
      OurCheck; RunProbe version @() 15; RunProbe env @() 15; RunProbe controller @() 15
      StopWebView; if (Test-Path $path) { Remove-Item $path -Force }; Move-Item "$Lab\one-file" $path
    }
  }
  Section 'restored'; RunProbe controller
}
function Scenario-damaged_repair {
  $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; StopWebView; Remove-Item "$dir\msedge.dll" -Force; Say 'BREAK msedge.dll missing, loader DLL present'; State; Probes
  Section 'the shipped app'; InstallApp; RunApp damaged 60
  Section 'bootstrapper'; Bootstrap; Probes
  Section 'standalone'; Standalone; State; Probes
  Section 'registered repair'; RunExe 'setup-repair' "$dir\Installer\setup.exe" '--msedgewebview --system-level --repair --verbose-logging' 120; RunProbe controller
  Section 'delete Clients key, bootstrapper'; Remove-Item "$Machine\Clients\$Id" -Recurse; Bootstrap; State; Probes
}
function Scenario-overrides {
  Section 'WEBVIEW2_BROWSER_EXECUTABLE_FOLDER missing folder'; $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = 'C:\nowhere'; Probes; $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = $null
  Section 'WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = Edge itself'; $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = (Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft\Edge\Application" -Directory | Where-Object Name -match '^\d' | Select-Object -First 1).FullName; Say $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER; Probes; $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = $null
  Section 'WEBVIEW2_USER_DATA_FOLDER unusable'; $env:WEBVIEW2_USER_DATA_FOLDER = 'Q:\nope'; Probes; $env:WEBVIEW2_USER_DATA_FOLDER = $null
  foreach ($root in 'HKLM:\SOFTWARE\Policies', 'HKCU:\Software\Policies') {
    $key = "$root\Microsoft\Edge\WebView2\BrowserExecutableFolder"
    Section "policy $key"; New-Item -Force $key | Out-Null; Set-ItemProperty $key '*' 'C:\nowhere'; Probes; Remove-Item $key -Recurse
  }
  $key = 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\ReleaseChannels'
  Section 'policy ReleaseChannels = beta only'; New-Item -Force $key | Out-Null; Set-ItemProperty $key '*' '1'; Probes; Remove-Item $key -Recurse
  Section 'bad WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'; $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--single-process --bogus'; RunProbe controller; $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $null
}
function Scenario-user_data {
  Section 'folder denied'; $d = "$Lab\udf-denied"; New-Item -ItemType Directory -Force $d | Out-Null; icacls $d /inheritance:r /deny "$($env:USERNAME):(OI)(CI)F" /deny 'Administrators:(OI)(CI)F' | Out-Null; RunProbe env @('--udf', "$d\x"); RunProbe controller @('--udf', "$d\x")
  Section 'read-only install folder, default location, real app'
  $ro = "$Lab\readonly"; New-Item -ItemType Directory -Force $ro | Out-Null; Copy-Item $Probe "$ro\probe.exe"; Expand-Archive (Get-Tool 'orx.zip') "$Lab\orx-zip" -Force; Copy-Item (Get-ChildItem "$Lab\orx-zip" -Recurse -Filter orx.exe).FullName $ro
  icacls $ro /inheritance:r /grant '*S-1-1-0:(OI)(CI)RX' | Out-Null; & "$ro\probe.exe" wry | Write-Host; RunApp readonly 40 "$ro\orx.exe"
  Section 'a file where the folder goes'; Set-Content "$Lab\udf-file" x; RunProbe env @('--udf', "$Lab\udf-file"); RunProbe controller @('--udf', "$Lab\udf-file")
  Section 'path that cannot exist'; RunProbe controller @('--udf', 'Q:\none')
  Section 'UNC path'; RunProbe controller @('--udf', '\\localhost\C$\lab\udf-unc')
  Section 'in use with the same options'; $d = "$Lab\udf-shared"
  $holder = Start-Process $Probe -ArgumentList "controller --udf $d --hold 60" -PassThru -WindowStyle Hidden; Start-Sleep 12
  RunProbe controller @('--udf', $d)
  Section 'in use with different options'; RunProbe env @('--udf', $d, '--browser-args', '--lang=fr'); RunProbe controller @('--udf', $d, '--browser-args', '--lang=fr'); Stop-Process $holder -Force; StopWebView
  Section 'made by a newer version'; $d = "$Lab\udf-newer"; RunProbe controller @('--udf', $d); StopWebView
  Get-ChildItem "$d\EBWebView" -Filter 'Last*' | ForEach-Object { Say "  $($_.Name): $(Get-Content $_.FullName)" }
  Set-Content "$d\EBWebView\Last Version" '999.0.0.0' -NoNewline; RunProbe controller @('--udf', $d); StopWebView
  Section 'corrupt profile'; [IO.File]::WriteAllBytes("$d\EBWebView\Local State", [byte[]](1..200)); [IO.File]::WriteAllBytes("$d\EBWebView\Default\Preferences", [byte[]](1..200)); RunProbe controller @('--udf', $d); StopWebView
  Section 'profile folder replaced by a file'; Remove-Item "$d\EBWebView\Default" -Recurse -Force; Set-Content "$d\EBWebView\Default" x; RunProbe controller @('--udf', $d); StopWebView
  Section 'locked Local State'; $d = "$Lab\udf-locked"; RunProbe controller @('--udf', $d); StopWebView; $lock = [IO.File]::Open("$d\EBWebView\Local State", 'Open', 'ReadWrite', 'None'); RunProbe controller @('--udf', $d); $lock.Close(); StopWebView
  Section 'lockfile held'; $lock = [IO.File]::Open("$d\EBWebView\lockfile", 'OpenOrCreate', 'ReadWrite', 'None'); RunProbe controller @('--udf', $d); $lock.Close(); StopWebView
}
function Scenario-execution_blocked {
  $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; $exe = "$dir\msedgewebview2.exe"
  Section 'IFEO debugger that does not exist'; $key = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\msedgewebview2.exe'
  New-Item -Force $key | Out-Null; Set-ItemProperty $key Debugger 'C:\nowhere.exe'; Probes; Remove-Item $key -Recurse
  Section 'execute denied by ACL'; takeown /f $exe | Out-Null; icacls $exe /deny '*S-1-1-0:(X)' | Out-Null; Probes; icacls $exe /remove:d '*S-1-1-0' | Out-Null
  Section 'process killed as it starts'; $killer = Start-Job { while ($true) { Get-Process msedgewebview2 -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 20 } }; Start-Sleep 3; RunProbe env; RunProbe controller; RunProbe wry; Stop-Job $killer
}
function Scenario-applocker {
  Section 'AppLocker denies msedgewebview2.exe'
  @"
<AppLockerPolicy Version="1"><RuleCollection Type="Exe" EnforcementMode="Enabled">
<FilePathRule Id="921cc481-6e17-4653-8f75-050b80acca20" Name="all" Description="" UserOrGroupSid="S-1-1-0" Action="Allow"><Conditions><FilePathCondition Path="*"/></Conditions></FilePathRule>
<FilePathRule Id="a61c8b2c-a319-4cd0-9690-d2177cad7b51" Name="no" Description="" UserOrGroupSid="S-1-1-0" Action="Deny"><Conditions><FilePathCondition Path="*\msedgewebview2.exe"/></Conditions></FilePathRule>
</RuleCollection></AppLockerPolicy>
"@ | Set-Content "$Lab\applocker.xml"
  sc.exe config appidsvc start= auto | Out-Null; Start-Service AppIDSvc; powershell.exe -NoProfile -Command "Set-AppLockerPolicy -XmlPolicy $Lab\applocker.xml"; gpupdate /force | Out-Null; Start-Sleep 15; Say "AppIDSvc: $((Get-Service AppIDSvc).Status)"; & "$(Value "$Machine\ClientState\$Id" 'EBWebView')\msedgewebview2.exe" --version; Say "direct start: last exit=$LASTEXITCODE $($Error[0])"; Probes; InstallApp; RunApp applocker 60; Section 'does a repair help'; Bootstrap; RunProbe controller
}
function Scenario-while_running {
  Section 'browser process killed'
  $p = Start-Process $Probe -ArgumentList "watch --udf $Lab\udf\w1 --hold 25" -PassThru -NoNewWindow -RedirectStandardOutput "$Lab\w1.txt"; Start-Sleep 12
  $browser = [int]([regex]::Match((Get-Content "$Lab\w1.txt" -Raw), 'browser_pid=(\d+)').Groups[1].Value); Stop-Process -Id $browser -Force; $p.WaitForExit(); Get-Content "$Lab\w1.txt" | Write-Host
  Section 'renderer killed'
  $p = Start-Process $Probe -ArgumentList "watch --udf $Lab\udf\w2 --hold 25" -PassThru -NoNewWindow -RedirectStandardOutput "$Lab\w2.txt"; Start-Sleep 12
  Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object CommandLine -match '--type=renderer' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }; $p.WaitForExit(); Get-Content "$Lab\w2.txt" | Write-Host
  Section 'the shipped app, browser process killed'; InstallApp; $app = RunApp open 60 -Keep; Start-Sleep 5; Shot 'open'
  Get-Process msedgewebview2 -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 12; Shot 'after-kill'
  Say "APP after the kill: alive=$(!$app.HasExited) windows: $([Win]::Of($app.Id, $false) -join ' ; ') webview processes: $((Get-Process msedgewebview2 -ErrorAction SilentlyContinue).Count)"
  $null = [Win]::Of($app.Id, $true); Start-Sleep 25; Say "APP after closing: alive=$(!$app.HasExited)"; StopWebView
  Section 'uninstalled while open'
  $p = Start-Process $Probe -ArgumentList "watch --udf $Lab\udf\w3 --hold 60" -PassThru -NoNewWindow -RedirectStandardOutput "$Lab\w3.txt"; Start-Sleep 10
  $v = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf; Copy-Item "$Runtime\$v\Installer" "$Lab\setup-copy" -Recurse
  RunExe 'uninstall' "$Runtime\$v\Installer\setup.exe" '--uninstall --msedgewebview --system-level --force-uninstall --verbose-logging' 120; State; $p.WaitForExit(); Get-Content "$Lab\w3.txt" | Write-Host; Probes
}
function Scenario-absent {
  $v = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf; StopWebView
  RunExe 'uninstall' "$Runtime\$v\Installer\setup.exe" '--uninstall --msedgewebview --system-level --force-uninstall --verbose-logging' 120; State; Probes
  Section 'the shipped app with no runtime'; Expand-Archive (Get-Tool 'orx.zip') "$Lab\orx-zip" -Force; RunApp absent 40 (Get-ChildItem "$Lab\orx-zip" -Recurse -Filter orx.exe).FullName
  Section 'our installer with no runtime'; InstallApp; State; Probes; RunApp installed
}
function Scenario-offline {
  $boot = Get-Tool 'bootstrapper.exe'; $alone = Get-Tool 'standalone-x64.exe'; $null = Get-Tool 'OpenResearch-Setup.exe'; HideFiles; Remove-Item "$Machine\Clients\$Id" -Recurse
  $hosts = 'msedge.api.cdp.microsoft.com', 'msedge.b.tlu.dl.delivery.mp.microsoft.com', 'msedge.sf.dl.delivery.mp.microsoft.com', 'msedge.f.tlu.dl.delivery.mp.microsoft.com', 'edge.microsoft.com', 'config.edge.skype.com', 'go.microsoft.com', 'msedgeextensions.sf.tlu.dl.delivery.mp.microsoft.com', 'msedge.f.dl.delivery.mp.microsoft.com'
  Add-Content C:\Windows\System32\drivers\etc\hosts ($hosts | ForEach-Object { "0.0.0.0 $_" }); ipconfig /flushdns | Out-Null
  Section 'our installer, Microsoft unreachable'; InstallApp
  Section 'bootstrapper, Microsoft unreachable'; Bootstrap; State; UpdateLog 15
  Section 'standalone, Microsoft unreachable'; Standalone; State; Probes
}
function Scenario-policy_blocked {
  $null = Get-Tool 'bootstrapper.exe'; $null = Get-Tool 'standalone-x64.exe'; $key = 'HKLM:\SOFTWARE\Policies\Microsoft\EdgeUpdate'; New-Item -Force $key | Out-Null
  Set-ItemProperty $key "Install$Id" 0 -Type DWord; HideFiles; Remove-Item "$Machine\Clients\$Id" -Recurse
  Section 'Install{guid}=0'; Bootstrap; State; UpdateLog 12; Standalone; State; RunProbe controller
  Section 'InstallDefault=0'; Remove-ItemProperty $key "Install$Id"; Set-ItemProperty $key 'InstallDefault' 0 -Type DWord; Bootstrap; State; Standalone; State; RunProbe controller
  Section 'Update{guid}=0 only'; Remove-Item $key -Recurse; New-Item -Force $key | Out-Null; Set-ItemProperty $key "Update$Id" 0 -Type DWord; Bootstrap; State; RunProbe controller
}
function Scenario-concurrent {
  $boot = Get-Tool 'bootstrapper.exe'; HideFiles; Remove-Item "$Machine\Clients\$Id" -Recurse
  $all = 1..3 | ForEach-Object { $p = Start-Process $boot '/silent /install' -PassThru -WindowStyle Hidden; $null = $p.Handle; $p }
  foreach ($p in $all) { $null = $p.WaitForExit(400000); Say ("RUN concurrent exit={0} 0x{0:X8}" -f $p.ExitCode) }; State; Probes
  Section 'killed part way, then again'; StopWebView; Remove-Item -Recurse -Force "$Lab\kept-$Version"; HideFiles; Remove-Item "$Machine\Clients\$Id" -Recurse
  $p = Start-Process $boot '/silent /install' -PassThru -WindowStyle Hidden; Start-Sleep 9; Get-Process MicrosoftEdge*, setup -ErrorAction SilentlyContinue | ForEach-Object { Say "  killing $($_.Name)" ; Stop-Process $_ -Force }; State; OurCheck; RunProbe version; Bootstrap; State; Probes
}
function Scenario-updater_broken {
  HideFiles; Remove-Item "$Machine\Clients\$Id" -Recurse
  Section 'EdgeUpdate folder gone, its registry left'; Get-Service edgeupdate* | Stop-Service -Force; Get-Process MicrosoftEdgeUpdate -ErrorAction SilentlyContinue | Stop-Process -Force; Rename-Item "${env:ProgramFiles(x86)}\Microsoft\EdgeUpdate" 'EdgeUpdate.gone'; Bootstrap; State; Probes
  Section 'EdgeUpdate services disabled'; Get-Service edgeupdate* | Set-Service -StartupType Disabled; StopWebView; $script:Version = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf; HideFiles2; State; Bootstrap; State; Probes
}
function HideFiles2 { Remove-Item -Recurse -Force "$Lab\kept-$Version" -ErrorAction SilentlyContinue; Remove-Item "$Machine\Clients\$Id" -Recurse -ErrorAction SilentlyContinue; Remove-Item -Recurse -Force "$Runtime\$Version" -ErrorAction SilentlyContinue }
function Scenario-u_probe { State; Probes }
function Scenario-u_app { InstallApp; RunApp user 45 }
function Scenario-u_bootstrap { Bootstrap; State; Probes }
function Scenario-u_standalone { Standalone; State; Probes }
function Scenario-u_delete_machine_key { Remove-Item "$Machine\Clients\$Id" -Recurse -ErrorVariable e -ErrorAction SilentlyContinue; Say "delete HKLM key: $(if ($e) { $e[0].Exception.Message } else { 'done' })" }
function Scenario-u_delete_user_key { Remove-Item "$($Views['HKCU'])\Clients\$Id" -Recurse -ErrorAction SilentlyContinue; Say 'deleted HKCU Clients key'; Bootstrap; State; Probes }
function Scenario-u_hide_files { StopWebView; Remove-Item "$env:LOCALAPPDATA\Microsoft\EdgeWebView\Application" -Recurse -Force; Say 'BREAK removed the per-user files'; State; Probes }
function Prepare {
  Copy-Item $PSScriptRoot "$Lab\src" -Recurse -Force; icacls $Lab /grant '*S-1-5-32-545:(OI)(CI)M' /T /Q | Out-Null
  foreach ($n in 'bootstrapper.exe', 'standalone-x64.exe', 'OpenResearch-Setup.exe') { $null = Get-Tool $n }
}
function AsStandard($inner) {
  if (!$script:Cred) {
    $secret = ConvertTo-SecureString ("Aa1!" + [guid]::NewGuid().ToString('N')) -AsPlainText -Force
    New-LocalUser labuser -Password $secret -PasswordNeverExpires | Out-Null; Add-LocalGroupMember -SID S-1-5-32-545 -Member labuser
    $script:Cred = [pscredential]::new("$env:COMPUTERNAME\labuser", $secret)
  }
  $out = "$Lab\out-$([guid]::NewGuid().ToString('N')).txt"
  $p = Start-Process 'C:\Program Files\PowerShell\7\pwsh.exe' -Credential $Cred -LoadUserProfile -WorkingDirectory $Lab -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "$Lab\src\lab.ps1", '-Scenario', $inner
  $null = $p.Handle; if (!$p.WaitForExit(600000)) { Say 'TIMED OUT' }
  Get-Content $out | ForEach-Object { Say "[labuser] $_" }
}
function AsUnelevated($inner) {
  $out = "$Lab\out-$([guid]::NewGuid().ToString('N')).txt"; $cmd = "$Lab\go-$([guid]::NewGuid().ToString('N')).cmd"
  "@echo off`r`n`"C:\Program Files\PowerShell\7\pwsh.exe`" -NoProfile -ExecutionPolicy Bypass -File $Lab\src\lab.ps1 -Scenario $inner > $out 2>&1`r`necho finished > $out.done" | Set-Content $cmd
  runas.exe /trustlevel:0x20000 "cmd.exe /c $cmd" | Out-Null
  $until = (Get-Date).AddMinutes(10); while (!(Test-Path "$out.done") -and (Get-Date) -lt $until) { Start-Sleep 1 }
  if (!(Test-Path "$out.done")) { Say 'TIMED OUT' }; Get-Content $out -ErrorAction SilentlyContinue | ForEach-Object { Say "[unelevated] $_" }
}
function Scenario-standard_user {
  Prepare
  Section 'healthy machine-wide runtime, standard user'; AsStandard u_probe
  Section 'machine-wide files gone, standard user'; HideFiles; AsStandard u_probe
  Section 'the shipped setup and app'; AsStandard u_app
  Section 'bootstrapper as the standard user'; AsStandard u_bootstrap
  Section 'standalone as the standard user'; AsStandard u_standalone
  Section 'can they delete the key'; AsStandard u_delete_machine_key
}
function Scenario-standard_user_absent {
  Prepare; $v = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf; StopWebView
  RunExe 'uninstall' "$Runtime\$v\Installer\setup.exe" '--uninstall --msedgewebview --system-level --force-uninstall --verbose-logging' 120
  Section 'nothing installed: the shipped setup as a standard user'; AsStandard u_app; AsStandard u_probe
  Section 'per-user files gone'; AsStandard u_hide_files; AsStandard u_bootstrap; AsStandard u_standalone
  Section 'delete the HKCU key'; AsStandard u_delete_user_key
}
function Scenario-unelevated_admin {
  Prepare
  Section 'healthy'; AsUnelevated u_probe
  Section 'machine-wide files gone'; HideFiles; AsUnelevated u_probe; AsUnelevated u_bootstrap; AsUnelevated u_standalone; AsUnelevated u_delete_machine_key
  Section 'an elevated repair by the same machine admin'; Remove-Item "$Machine\Clients\$Id" -Recurse; Bootstrap; State; AsUnelevated u_probe
}
function Scenario-same_version_bootstrapper {
  Standalone; HideFiles; State
  Section 'bootstrapper, registered version is the latest'; Bootstrap; State; Probes; UpdateLog 20
  Section 'standalone'; Standalone; State; Probes
  Section 'registered repair'; Repair; State; Probes
  Section 'delete Clients key, bootstrapper'; Remove-Item "$Machine\Clients\$Id" -Recurse -ErrorAction SilentlyContinue; Bootstrap; State; Probes
}
function Scenario-same_version_standalone {
  Standalone; HideFiles; State
  Section 'standalone, registered version is the latest'; Standalone; State; Probes; UpdateLog 20
  Section 'pv set to 0.0.0.0, standalone'; if (!(Test-Path "$Runtime\$Version")) { Set-ItemProperty "$Machine\Clients\$Id" pv '0.0.0.0'; Standalone; State; Probes }
}
function Scenario-same_version_repair {
  Standalone; HideFiles; State
  Section 'registered repair first'; Repair; State; Probes; UpdateLog 20
  Section 'msedge.dll missing, registered repair'; StopWebView; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; Remove-Item "$dir\msedge.dll" -Force -ErrorAction SilentlyContinue; RunProbe controller; Repair; State; RunProbe controller
  Section 'pinned old version: Clients pv newer than anything'; HideFiles; Set-ItemProperty "$Machine\Clients\$Id" pv '999.0.0.0'; Bootstrap; Standalone; Repair; State; Probes
}
function Scenario-retry_in_process {
  foreach ($case in 'everything missing', 'msedge.dll missing') {
    Section "one process, $case, repaired by the bootstrapper while it waits"
    if ($case -eq 'everything missing') { HideFiles } else { StopWebView; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; Remove-Item "$dir\msedge.dll" -Force }
    Remove-Item "$Machine\Clients\$Id" -Recurse -ErrorAction SilentlyContinue
    $p = Start-Process $Probe -ArgumentList "retry --udf $Lab\udf\r$([guid]::NewGuid().ToString('N')) --hold 240" -PassThru -NoNewWindow -RedirectStandardOutput "$Lab\r.txt"
    Start-Sleep 5; Bootstrap; $null = $p.WaitForExit(120000); Get-Content "$Lab\r.txt" | Write-Host; State; RunProbe controller
  }
}
function Scenario-old_runtime { OldRuntimes '93.0.961.52', '109.0.1518.78', '111.0.1661.62' }
function Scenario-old_runtime_a { OldRuntimes '115.0.1901.203', '116.0.1938.81', '119.0.2151.97' }
function Scenario-old_runtime_b { OldRuntimes '122.0.2365.92', '123.0.2420.97', '131.0.2903.86' }
function OldRuntimes($versions) {
  foreach ($v in $versions) {
    Section "fixed version $v"
    & curl.exe -sSL --retry 3 -o "$Lab\rt.zip" -w "  GET status=%{http_code}`n" "https://api.nuget.org/v3-flatcontainer/webview2.runtime.x64/$v/webview2.runtime.x64.$v.nupkg" | Write-Host
    Expand-Archive "$Lab\rt.zip" "$Lab\rt-$v" -Force
    $exe = Get-ChildItem "$Lab\rt-$v" -Recurse -Filter msedgewebview2.exe | Select-Object -First 1; if (!$exe) { Say '  not published'; continue }
    $key = 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\BrowserExecutableFolder'; New-Item -Force $key | Out-Null; Set-ItemProperty $key '*' $exe.DirectoryName
    RunProbe version; RunProbe controller; RunProbe wry; InstallApp; $app = RunApp "old-$v" 60 -Keep; Start-Sleep 6; Shot "late-$v"; StopWebView; Start-Sleep 2
  }
}
function Scenario-real_app_close {
  InstallApp; RunApp healthy; HideFiles; RunApp broken
  Section 'second launch while the error is up'
  $app = RunApp first 40 -Keep; $again = Start-Process "$env:LOCALAPPDATA\Programs\OpenResearch\orx.exe" 'app' -PassThru -WindowStyle Hidden; $null = $again.Handle
  $null = $again.WaitForExit(20000); Say "second launch exited=$($again.HasExited) code=$($again.ExitCode) its windows: $([Win]::Of($again.Id, $false) -join ';'); first still shows: $([Win]::Of($app.Id, $false) -join ' ; ')"; StopWebView
  Section 'interactive setup, last page'; Say 'covered by reading OpenResearch.iss: WebView2Installed is true, so Launch stays offered'
}
function Scenario-udf_hang {
  $d = "$Lab\udf-denied"; New-Item -ItemType Directory -Force $d | Out-Null; icacls $d /inheritance:r /deny '*S-1-1-0:(OI)(CI)F' | Out-Null; Set-Content "$Lab\udf-file" x
  RunProbe controller
  foreach ($udf in "$d\x", "$Lab\udf-file", 'Q:\none') { foreach ($turn in 1..2) {
    Section "$udf turn $turn"; StopWebView; RunProbe env @('--udf', $udf); RunProbe controller @('--udf', $udf) 60; StopWebView
    $env:WEBVIEW2_USER_DATA_FOLDER = $udf; RunProbe wry @() 60; $env:WEBVIEW2_USER_DATA_FOLDER = $null } }
  Section 'the shipped app, unusable folder'; InstallApp; $env:WEBVIEW2_USER_DATA_FOLDER = "$d\x"; RunApp denied 75; $env:WEBVIEW2_USER_DATA_FOLDER = "$Lab\udf-file"; RunApp file 75; $env:WEBVIEW2_USER_DATA_FOLDER = $null
  Section 'the shipped app, its own profile folder is a file'; $own = "$env:LOCALAPPDATA\Programs\OpenResearch\orx.exe.WebView2"; StopWebView; Remove-Item $own -Recurse -Force -ErrorAction SilentlyContinue; Set-Content $own x; RunApp ownfile 75
}
function Scenario-unelevated_absent {
  Prepare; $v = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf; StopWebView
  RunExe 'uninstall' "$Runtime\$v\Installer\setup.exe" '--uninstall --msedgewebview --system-level --force-uninstall --verbose-logging' 120
  Section 'nothing registered: shipped setup from an unelevated admin'; AsUnelevated u_app; AsUnelevated u_probe
  Section 'per-user files gone'; AsUnelevated u_hide_files; AsUnelevated u_bootstrap
  Section 'per-user files gone, standalone'; AsUnelevated u_hide_files; AsUnelevated u_standalone
  Section 'per-user files gone, elevated bootstrapper'; AsUnelevated u_hide_files; Bootstrap; State; Probes
}
function Scenario-inno_check {
  $iss = @"
[Setup]
AppName=lab
AppVersion=1
DefaultDirName={tmp}\lab
PrivilegesRequired=lowest
Uninstallable=no
OutputDir=C:\lab\inno
OutputBaseFilename=check
[Code]
procedure CurStepChanged(CurStep: TSetupStep);
var Code: Integer; Ran: Boolean;
begin
  if CurStep <> ssPostInstall then Exit;
  Ran := Exec('C:\lab\probe\webview2-lab.exe', 'controller --timeout 30 --udf ' + ExpandConstant('{tmp}\check'), '', SW_HIDE, ewWaitUntilTerminated, Code);
  Log('LABCHECK ran=' + IntToStr(Integer(Ran)) + ' code=' + IntToStr(Code));
end;
"@
  Set-Content "$Lab\check.iss" $iss; & "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q "$Lab\check.iss"
  foreach ($state in 'healthy', 'broken') { Section $state; if ($state -eq 'broken') { HideFiles }; OurCheck; RunExe 'check-setup' "$Lab\inno\check.exe" "/VERYSILENT /LOG=$Lab\inno-$state.log"; Get-Content "$Lab\inno-$state.log" | Select-String LABCHECK | ForEach-Object { Say "  $_" } }
}
function Scenario-app_hangs {
  InstallApp; RunProbe controller; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'
  foreach ($file in 'msedge.dll', 'msedgewebview2.exe', 'resources.pak') {
    Section "$file $(if ($file -eq 'resources.pak') { 'missing' } else { 'empty' })"; StopWebView; Move-Item "$dir\$file" "$Lab\one-file" -Force; if ($file -ne 'resources.pak') { New-Item "$dir\$file" -ItemType File | Out-Null }
    RunProbe wry @() 90; StopWebView; RunApp "hang-$file" 100; StopWebView
    if (Test-Path "$dir\$file") { Remove-Item "$dir\$file" -Force }; Move-Item "$Lab\one-file" "$dir\$file"
  }
  Section 'icudtl.dat truncated: the app itself'; Move-Item "$dir\icudtl.dat" "$Lab\one-file" -Force; [IO.File]::WriteAllBytes("$dir\icudtl.dat", [byte[]](1..200)); RunProbe wry; RunApp crash 40
  Get-CimInstance Win32_Process -Filter "Name='orx.exe'" | ForEach-Object { Say "  still running: $($_.CommandLine)" }
}
function Scenario-app_after_crash {
  InstallApp; $app = RunApp open 60 -Keep; Start-Sleep 4; Get-Process msedgewebview2 -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 5; Shot 'blank'
  Say "after the kill: $([Win]::Of($app.Id, $false) -join ' ; ')"; $null = [Win]::Of($app.Id, $true); $null = $app.WaitForExit(30000); Say "closing the blank window: exited=$($app.HasExited)"; StopWebView
  Section 'renderer only'; $app = RunApp open2 60 -Keep; Start-Sleep 4; Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object CommandLine -match '--type=renderer' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }; Start-Sleep 5; Shot 'renderer'; $null = [Win]::Of($app.Id, $true); $null = $app.WaitForExit(30000); Say "closing: exited=$($app.HasExited)"
}
function Scenario-retry_after_hang {
  Section 'one process: hangs, is repaired meanwhile, tries again'; RunProbe controller
  $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; StopWebView; Move-Item "$dir\msedge.dll" "$Lab\one-file" -Force; New-Item "$dir\msedge.dll" -ItemType File | Out-Null
  $p = Start-Process $Probe -ArgumentList "retry --udf $Lab\udf\rh --hold 240" -PassThru -NoNewWindow -RedirectStandardOutput "$Lab\r.txt"
  Start-Sleep 40; Bootstrap; $null = $p.WaitForExit(180000); Get-Content "$Lab\r.txt" | Write-Host; State; RunProbe controller
  Section 'same version damaged: which installer rewrites it'; StopWebView; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; Remove-Item "$dir\msedge.dll" -Force; RunProbe controller; Bootstrap; Say "  msedge.dll back: $(Test-Path "$dir\msedge.dll")"; RunProbe controller; Standalone; Say "  msedge.dll back: $(Test-Path "$dir\msedge.dll")"; RunProbe controller
}
function Scenario-issue_win11 {
  HideFiles; State; Probes; Section 'the shipped app'; InstallApp; RunApp win11
  Section 'elevated bootstrapper'; Bootstrap; State; Probes; RunApp win11-repaired
}
function Scenario-unelevated_client_state {
  Prepare; StopWebView; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; Remove-Item "$Machine\Clients\$Id" -Recurse; Remove-Item "$dir\msedge.dll" -Force
  Say 'BREAK HKLM Clients key gone, HKLM ClientState points at a damaged folder'; AsUnelevated u_probe; AsUnelevated u_bootstrap
  Section 'then elevated'; Bootstrap; State; AsUnelevated u_probe
}
function Scenario-in_use {
  $holder = Start-Process $Probe -ArgumentList "controller --udf $Lab\udf\hold --hold 400" -PassThru -WindowStyle Hidden; Start-Sleep 14
  Section 'another app is using the runtime: registry value lost'; Remove-ItemProperty "$Machine\ClientState\$Id" EBWebView; State; RunProbe controller; Bootstrap; State; Probes
  Section 'same version, value lost again, still in use'; $second = Start-Process $Probe -ArgumentList "controller --udf $Lab\udf\hold2 --hold 300" -PassThru -WindowStyle Hidden; Start-Sleep 8
  Remove-ItemProperty "$Machine\ClientState\$Id" EBWebView; Bootstrap; State; Probes
  Section 'same version, a file deleted under the running app'; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'
  foreach ($file in 'msedgewebview2.exe', 'EBWebView\x64\EmbeddedBrowserWebView.dll') { try { Rename-Item "$dir\$file" "$((Split-Path $file -Leaf)).gone" -ErrorAction Stop; Say "  renamed $file" } catch { Say "  could not rename ${file}: $($_.Exception.Message)" } }
  RunProbe version; RunProbe controller; Bootstrap; State; Probes; Say "holders alive: $(!$holder.HasExited) $(!$second.HasExited)"
}
function Scenario-same_profile {
  $env:WEBVIEW2_USER_DATA_FOLDER = "$Lab\udf\same"
  foreach ($turn in 1..6) { RunProbe controller @('--udf', "$Lab\udf\same"); RunProbe wry }
  Section 'child killed by force, then a build at once'
  foreach ($turn in 1..4) {
    $p = Start-Process $Probe -ArgumentList "controller --udf $Lab\udf\same --hold 60" -PassThru -WindowStyle Hidden; Start-Sleep 5
    taskkill /T /F /PID $p.Id | Out-Null; RunProbe wry
  }
  $env:WEBVIEW2_USER_DATA_FOLDER = $null
  Section 'browser killed and built again in one process'; RunProbe rebuild
}
function Boxes { Get-Process | Where-Object { $_.MainWindowTitle -and $_.ProcessName -match 'msedgewebview2|csrss|webview2-lab|WerFault' } | ForEach-Object { Say "  box: $($_.ProcessName) '$($_.MainWindowTitle)' $([Win]::Of($_.Id, $false) -join ';')" } }
function Scenario-no_boxes {
  RunProbe controller; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'
  foreach ($file in 'msedge.dll', 'msedgewebview2.exe', 'msedge_elf.dll', 'resources.pak') {
    Section "$file $(if ($file -match 'pak') { 'missing' } else { 'empty' })"; StopWebView; Move-Item "$dir\$file" "$Lab\one-file" -Force; if ($file -notmatch 'pak') { New-Item "$dir\$file" -ItemType File | Out-Null }
    RunProbe controller @() 15; Boxes; Shot "$file-default"; StopWebView
    RunProbe controller @('--no-boxes') 15; Boxes; StopWebView
    if (Test-Path "$dir\$file") { Remove-Item "$dir\$file" -Force }; Move-Item "$Lab\one-file" "$dir\$file"
  }
  $d = "$Lab\udf-denied"; New-Item -ItemType Directory -Force $d | Out-Null; icacls $d /inheritance:r /deny '*S-1-1-0:(OI)(CI)F' | Out-Null; Set-Content "$Lab\udf-file" x
  foreach ($udf in "$d\x", "$Lab\udf-file") { Section $udf
    $p = Start-Process $Probe -ArgumentList "controller --udf $udf --timeout 15" -PassThru -NoNewWindow; Start-Sleep 9; Boxes; Shot "udf-$(Split-Path $udf -Leaf)"; $p.WaitForExit(); StopWebView
    RunProbe controller @('--udf', $udf, '--no-boxes') 15; StopWebView }
}
function Scenario-inside_the_loop {
  RunProbe controller; RunProbe inloop @() 20
  Section 'stuck, cancelled inside the event loop, file put back, built again in the same loop'
  $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; StopWebView; Move-Item "$dir\msedge.dll" "$Lab\one-file" -Force; New-Item "$dir\msedge.dll" -ItemType File | Out-Null
  $p = Start-Process $Probe -ArgumentList 'inloop --timeout 10' -PassThru -NoNewWindow -RedirectStandardOutput "$Lab\loop.txt"; $null = $p.Handle
  Start-Sleep 24; Get-Process msedgewebview2 -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1; Remove-Item "$dir\msedge.dll" -Force; Move-Item "$Lab\one-file" "$dir\msedge.dll"
  $null = $p.WaitForExit(90000); Get-Content "$Lab\loop.txt" | Write-Host; Say "exited=$($p.HasExited) code=$($p.ExitCode)"
}
function DropPv { RunExe 'reg-delete' "$env:SystemRoot\System32\reg.exe" "delete `"HKLM\SOFTWARE\Microsoft\EdgeUpdate\Clients\$Id`" /v pv /f /reg:32" 30 }
function Scenario-pv_newer {
  Section 'files gone, registered version newer than Microsoft ships'; HideFiles; Set-ItemProperty "$Machine\Clients\$Id" pv '999.0.0.0'; Set-ItemProperty "$Machine\ClientState\$Id" pv '999.0.0.0'; State
  Bootstrap; State; RunProbe version
  Section 'only the pv value removed, then the bootstrapper'; DropPv; State; Bootstrap; State; Probes
  Section 'files damaged in place, registered version newer'; StopWebView; $dir = Value "$Machine\ClientState\$Id" 'EBWebView'; Remove-Item "$dir\msedge.dll" -Force; Set-ItemProperty "$Machine\Clients\$Id" pv '999.0.0.0'; Bootstrap; RunProbe controller; DropPv; Bootstrap; State; Probes
}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes -ErrorAction SilentlyContinue
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Dpi {
  [DllImport("user32.dll")] static extern IntPtr GetWindowDpiAwarenessContext(IntPtr h);
  [DllImport("user32.dll")] static extern int GetAwarenessFromDpiAwarenessContext(IntPtr c);
  public static int Of(IntPtr h) { return GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(h)); }
}
'@
function Windows($id) {
  $by = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ProcessIdProperty, [int]$id)
  [System.Windows.Automation.AutomationElement]::RootElement.FindAll('Children', $by) | Where-Object { $_.Current.Name -and !$_.Current.IsOffscreen }
}
function Describe($w) { $all = $w.FindAll('Descendants', [System.Windows.Automation.Condition]::TrueCondition); "title='$($w.Current.Name)' class=$($w.Current.ClassName) dpi=$([Dpi]::Of([IntPtr]$w.Current.NativeWindowHandle)) :: $((($all | ForEach-Object { "$($_.Current.ControlType.ProgrammaticName -replace 'ControlType.'):$($_.Current.Name)" }) | Select-Object -First 14) -join ' | ')" }
function Click($w, $name) {
  $by = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, $name)
  $b = $w.FindFirst('Descendants', $by); if (!$b) { Say "  no button $name"; return }
  $b.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); Say "CLICK $name"
}
function Fixed($label, $click, [int]$wait = 260) {
  $from = if ($env:APPDIR) { $env:APPDIR } else { "$Lab\app" }; $p = Start-Process "$from\OpenResearch.exe" -PassThru; Start-Sleep 2; $begun = Get-Date; $last = ''; $clicked = $false; $app = $null
  while (((Get-Date) - $begun).TotalSeconds -lt $wait) {
    $app = Get-CimInstance Win32_Process -Filter "Name='orx.exe'" | Where-Object CommandLine -match 'orx.exe"? +"?app' | Select-Object -First 1
    if (!$app) { Say "FIXED $label app process gone after $([int]((Get-Date) - $begun).TotalSeconds) s"; break }
    $w = Windows $app.ProcessId | Select-Object -First 1
    if ($w) {
      $text = Describe $w
      if ($w.Current.Name -ne $last) { $last = $w.Current.Name; Say "FIXED $label at $([int]((Get-Date) - $begun).TotalSeconds) s: $text"; Start-Sleep 1; Shot "$label-$($last -replace '[^A-Za-z]')"
        if ($last -match "can.t open its window" -and !$clicked) { $clicked = $true; Click $w $click; Start-Sleep 1; continue }
        if ($last -eq 'OpenResearch stopped') { Click $w 'OK'; Start-Sleep 2; continue }
        if ($last -notmatch 'can.t open') { Start-Sleep 6; Shot "$label-open"; $null = [Win]::Of($app.ProcessId, $true); Start-Sleep 6 }
      }
    }
    Start-Sleep -Milliseconds 400
  }
  $left = Get-CimInstance Win32_Process -Filter "Name='orx.exe'" | ForEach-Object CommandLine; Say "FIXED $label left running: $(if ($left) { $left -join ' ; ' } else { 'none' })"
  Say "FIXED $label temp folders: $((Get-ChildItem $env:TEMP -Filter '.orx-update-*' -ErrorAction SilentlyContinue).Count)"; StopWebView
}
function Scenario-f_repair { State; RunProbe version; Fixed $env:LABEL 'Repair'; State; RunProbe controller }
function Scenario-f_quit { Fixed quit 'Quit' 30 }
function AsLimited($inner, $label) {
  $out = "$Lab\out-$([guid]::NewGuid().ToString('N')).txt"
  $a = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument "/c set LABEL=$label&& `"C:\Program Files\PowerShell\7\pwsh.exe`" -NoProfile -ExecutionPolicy Bypass -File $Lab\src\lab.ps1 -Scenario $inner > $out 2>&1"
  Register-ScheduledTask lab -Force -Action $a -Principal (New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Limited) | Out-Null
  Start-ScheduledTask lab; Start-Sleep 3; $until = (Get-Date).AddMinutes(8)
  while ((Get-ScheduledTask lab).State -eq 'Running' -and (Get-Date) -lt $until) { Start-Sleep 2 }
  Get-Content $out | ForEach-Object { Say "[limited] $_" }
}
$Uac = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System'
function Block($on) { $h = 'C:\Windows\System32\drivers\etc\hosts'; if ($on) { Copy-Item $h "$Lab\hosts"; Add-Content $h "`r`n0.0.0.0 go.microsoft.com" } else { Copy-Item "$Lab\hosts" $h -Force }; ipconfig /flushdns | Out-Null }
function Scenario-fix_admin {
  Prepare; Section 'healthy: nothing new appears'; $env:LABEL = 'healthy'; Scenario-f_repair
  Section '#1223: files gone, limited admin, prompt approved by policy'; Set-ItemProperty $Uac ConsentPromptBehaviorAdmin 0; HideFiles; AsLimited f_quit quit; AsLimited f_repair approved
}
function Scenario-fix_refused {
  Prepare; HideFiles; Section 'standard user, elevation refused by policy'; Set-ItemProperty $Uac ConsentPromptBehaviorUser 0; $env:LABEL = 'refused'; AsStandard f_repair
}
function Scenario-fix_offline {
  Prepare; HideFiles; Section 'go.microsoft.com unreachable'; Block $true; $env:LABEL = 'offline'; Scenario-f_repair
  Section 'back online, same click'; Block $false; $env:LABEL = 'online'; Scenario-f_repair
}
function Scenario-fix_first_install {
  Prepare; $v = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf; StopWebView
  RunExe 'uninstall' "$Runtime\$v\Installer\setup.exe" '--uninstall --msedgewebview --system-level --force-uninstall --verbose-logging' 120
  Section 'new setup, offline, no WebView2'; Block $true; Copy-Item "$Lab\app\OpenResearch-Setup.exe" "$Lab\get\OpenResearch-Setup.exe" -Force; InstallApp; Block $false; $env:LABEL = 'afterofflinesetup'; Set-ItemProperty $Uac ConsentPromptBehaviorAdmin 0; AsLimited f_repair afterofflinesetup
  Section 'removed again, new setup online'; Get-ChildItem "$env:LOCALAPPDATA\Microsoft\EdgeWebView" -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue; Remove-Item "$($Views['HKCU'])\Clients\$Id" -Recurse -ErrorAction SilentlyContinue; InstallApp; State; $env:LABEL = 'aftersetup'; Scenario-f_repair
}
function Scenario-fix_override { Prepare; $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = 'C:\nowhere'; $env:LABEL = 'override'; Scenario-f_repair }
function AsFilteredAdmin($inner) {
  $secret = ConvertTo-SecureString ("Aa1!" + [guid]::NewGuid().ToString('N')) -AsPlainText -Force
  New-LocalUser labuser -Password $secret -PasswordNeverExpires -ErrorAction SilentlyContinue | Out-Null; Add-LocalGroupMember -SID S-1-5-32-544 -Member labuser -ErrorAction SilentlyContinue; Add-LocalGroupMember -SID S-1-5-32-545 -Member labuser -ErrorAction SilentlyContinue
  $script:Cred = [pscredential]::new("$env:COMPUTERNAME\labuser", $secret); AsStandard $inner
}
function Scenario-fix_filtered { Prepare; HideFiles; Set-ItemProperty $Uac ConsentPromptBehaviorAdmin 0; $env:LABEL = 'filtered'; AsFilteredAdmin f_repair }
function Scenario-f_setup { InstallApp }
function Scenario-fix_offline_user {
  Prepare; Copy-Item "$Lab\app\OpenResearch-Setup.exe" "$Lab\get\OpenResearch-Setup.exe" -Force
  $v = Split-Path (Value "$Machine\ClientState\$Id" 'EBWebView') -Leaf; StopWebView
  RunExe 'uninstall' "$Runtime\$v\Installer\setup.exe" '--uninstall --msedgewebview --system-level --force-uninstall --verbose-logging' 120
  AsStandard u_none; $sid = (Get-LocalUser labuser).SID.Value
  New-NetFirewallRule -DisplayName lab -Direction Outbound -Action Block -Protocol TCP -RemotePort 443 -LocalUser "D:(A;;CC;;;$sid)" | Out-Null
  Section 'no WebView2, this user offline: new setup, then the app'; $env:APPDIR = ''; AsStandard f_setup; $env:LABEL = 'offline'; AsStandard f_repair
  Section 'online again, no administrator'; Remove-NetFirewallRule -DisplayName lab; Set-ItemProperty $Uac ConsentPromptBehaviorUser 0; $env:LABEL = 'online'; AsStandard f_repair
}
function Scenario-u_none { Say 'signed in' }
function Scenario-close_compare {
  InstallApp
  foreach ($turn in 1..5) { $env:APPDIR = "$env:LOCALAPPDATA\Programs\OpenResearch"; Fixed "shipped$turn" '' 45; $env:APPDIR = ''; Fixed "new$turn" '' 45 }
}
function Scenario-stuck_installer {
  $line = (Get-Content "$PSScriptRoot\run-line.txt" -Raw).Trim().Replace('600000', '4000'); $env:SETUP = "$env:SystemRoot\System32\notepad.exe"
  $begun = Get-Date; $out = powershell.exe -NoProfile -Command $line 2>&1; Say "STUCK after $([int]((Get-Date) - $begun).TotalSeconds) s: $out"; Get-Process notepad -ErrorAction SilentlyContinue | Stop-Process -Force
}
function Scenario-first_close {
  Prepare; AsStandard f_close
}
function Scenario-f_close {
  $p = Start-Process "$Lab\app\OpenResearch.exe" -PassThru; $until = (Get-Date).AddSeconds(60); $app = $null; $w = $null
  while ((Get-Date) -lt $until -and !$w) { Start-Sleep 1; $app = Get-CimInstance Win32_Process -Filter "Name='orx.exe'" | Where-Object CommandLine -match 'orx.exe"? +"?app' | Select-Object -First 1; if ($app) { $w = Windows $app.ProcessId | Select-Object -First 1 } }
  Say "OPEN $(Describe $w)"; Start-Sleep 6
  try { Say "PENDING $(Invoke-RestMethod http://127.0.0.1:4792/api/pending-work | ConvertTo-Json -Compress -Depth 6)" } catch { Say "PENDING $_" }
  $null = [Win]::Of($app.ProcessId, $true); Start-Sleep 12
  $w = Windows $app.ProcessId | Select-Object -First 1; Say "AFTER CLOSE $(if ($w) { Describe $w } else { 'gone' })"; Shot 'afterclose'
}
