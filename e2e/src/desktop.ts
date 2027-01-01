import { spawnSync } from 'node:child_process'

export const DEBUG_PORT = 9333

const FIND = `
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -Namespace Win32 -Name User -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern System.IntPtr SendMessage(System.IntPtr window, int message, System.IntPtr a, System.IntPtr b);'
$everything = [System.Windows.Automation.Condition]::TrueCondition
function Named($parent, $name) {
  $parent.FindFirst('Descendants', (New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $name))
}
$dialog = Named ([System.Windows.Automation.AutomationElement]::RootElement) $env:ORX_E2E_DIALOG
if (-not $dialog) { exit }
`

function inDialog(title: string, script: string, button = '') {
  const { stdout, stderr, status } = spawnSync('powershell', ['-NoProfile', '-Command', FIND + script], {
    encoding: 'utf8',
    env: { ...process.env, ORX_E2E_DIALOG: title, ORX_E2E_BUTTON: button },
  })
  if (status !== 0 || stderr) throw new Error(`Could not look at the dialog “${title}”: ${stderr}`)
  return stdout.trim()
}

export const dialogText = (title: string) => inDialog(title, `$dialog.FindAll('Descendants', $everything) | ForEach-Object { $_.Current.Name }`)

export const pressInDialog = (title: string, button: string) =>
  inDialog(title, `[void][Win32.User]::SendMessage([IntPtr](Named $dialog $env:ORX_E2E_BUTTON).Current.NativeWindowHandle, 0xF5, [IntPtr]::Zero, [IntPtr]::Zero)`, button)

function powershell(script: string) {
  const { stdout, stderr, status } = spawnSync('powershell', ['-NoProfile', '-Command', script], { encoding: 'utf8' })
  if (status !== 0) throw new Error(`PowerShell failed on ${script}: ${stderr}`)
  return stdout.trim()
}

export const killServerIn = (folder: string) =>
  powershell(`$servers = @(Get-CimInstance Win32_Process -Filter "Name='orx.exe'" | Where-Object { $_.ExecutablePath -like '${folder}\\*' -and $_.CommandLine -match '--app-window' }); if ($servers.Count -ne 1) { throw "$($servers.Count) servers" }; Stop-Process -Force -Id $servers[0].ProcessId`)

export const closeWindow = (pid: number) => powershell(`if (-not (Get-Process -Id ${pid}).CloseMainWindow()) { throw 'no window' }`)
