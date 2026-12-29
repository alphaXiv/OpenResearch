param([string]$Title, [string]$Click)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$root = [System.Windows.Automation.AutomationElement]::RootElement
$named = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $Title
$deadline = (Get-Date).AddSeconds(60)
do { $window = $root.FindFirst('Descendants', $named); if (-not $window) { Start-Sleep -Milliseconds 200 } } until ($window -or (Get-Date) -gt $deadline)
if (-not $window) {
  "no window named $Title; top level windows:"
  $root.FindAll('Children', [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { "$($_.Current.ClassName) | $($_.Current.Name)" }
  exit 1
}
$window.FindAll('Descendants', [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { "$($_.Current.ControlType.ProgrammaticName) | $($_.Current.Name)" }
if ($Click) {
  $button = $window.FindFirst('Descendants', (New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $Click))
  $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
  "clicked $Click"
}
