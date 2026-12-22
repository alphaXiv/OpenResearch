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
& "$Root\node.exe" "$Root\proof.mjs" $Codex "$work\w" $Rounds 2>&1
"proof exit code: $LASTEXITCODE"
