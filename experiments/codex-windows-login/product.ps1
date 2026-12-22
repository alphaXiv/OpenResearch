param([string]$Mode, [string]$Codex, [string]$Old)
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$root = 'C:\orxprobe'
$work = "$root\work"
New-Item -ItemType Directory -Force $work, "$root\tmp-$Mode" | Out-Null
$env:TEMP = $env:TMP = "$root\tmp-$Mode"
"=== $Mode as $(whoami)"
whoami /groups | Select-String 'S-1-5-32-544'
"developer mode: $((Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock').AllowDevelopmentWithoutDevLicense)"
Set-Content "$work\t-$Mode" 'x'
cmd /c mklink "$work\l-$Mode" "$work\t-$Mode"
"soft link attempt exit code: $LASTEXITCODE"
$env:HOME = $work
git config --global user.name probe
git config --global user.email probe@example.invalid
git config --global --add safe.directory '*'
& "$root\node.exe" "$root\product.mjs" "$root\neu\orx.exe" $Old $Codex "$root\wrap" $work 'X:\' $Mode "$root\main\orx.exe" 2>&1
"driver exit code: $LASTEXITCODE"
