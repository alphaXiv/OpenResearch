param([string]$Root, [string]$Codex, [string]$Label, [string]$Rounds)
$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$env:TEMP = $env:TMP = "$Root\out-$Label\tmp"
New-Item -ItemType Directory -Force $env:TEMP | Out-Null
$work = "$Root\out-$Label"
"=== $Label"
whoami
whoami /groups | Select-String 'S-1-5-32-544|Mandatory Label'
whoami /priv
"developer mode: $((Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock' -ErrorAction SilentlyContinue).AllowDevelopmentWithoutDevLicense)"
Set-Content "$work\target.json" 'REAL-CONTENT'
cmd /c mklink "$work\symlink.json" "$work\target.json"
"symlink attempt exit code: $LASTEXITCODE"
& "$Root\linktool.exe" inspect "$work\target.json"
foreach ($kind in 'junction-dir', 'junction-file') {
  "--- $kind"
  & "$Root\linktool.exe" $kind "$work\$kind.json" "$work\target.json"
  "create exit code: $LASTEXITCODE"
  & "$Root\linktool.exe" inspect "$work\$kind.json"
  & "$Root\linktool.exe" guarded "$work\$kind.json"
  "node plain read: $(& "$Root\node.exe" -e "try{console.log(require('fs').readFileSync(process.argv[1],'utf8').trim())}catch(e){console.log(e.message)}" "$work\$kind.json")"
}
$jobs = foreach ($part in 'share', 'exec', 'race', 'config', 'link', 'save') {
  $log = "$work\$part.log"
  $process = Start-Process "$Root\node.exe" -ArgumentList "`"$Root\probe.mjs`"", "`"$Codex`"", "`"$work\w-$part`"", "`"$Root\linktool.exe`"", $Rounds, $part -RedirectStandardOutput $log -RedirectStandardError "$log.err" -PassThru -NoNewWindow
  [pscustomobject]@{ Part = $part; Log = $log; Process = $process }
}
foreach ($job in $jobs) {
  if (-not $job.Process.WaitForExit(600000)) { "FAIL | $($job.Part) hung"; $job.Process.Kill() }
  "##### $Label / $($job.Part)"
  Get-Content -Encoding UTF8 $job.Log, "$($job.Log).err"
}
