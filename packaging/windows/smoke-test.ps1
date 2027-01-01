# Installs the packed Putter, starts it, and checks that it shows its window.
# Usage: smoke-test.ps1 DIST_DIR
param([string]$Dist)
$ErrorActionPreference = 'Stop'
$setup = (Get-ChildItem "$Dist\*-setup.exe").FullName
$p = Start-Process $setup '/VERYSILENT /SUPPRESSMSGBOXES /CURRENTUSER' -Wait -PassThru
if ($p.ExitCode) { throw "setup ended with $($p.ExitCode)" }
$app = "$env:LOCALAPPDATA\Programs\Putter"
Get-ChildItem $app | Format-Table Name, Length
& "$app\putter-cli.exe" --version
if ($LASTEXITCODE) { throw 'putter-cli failed' }
$putter = Start-Process "$app\putter.exe" '--shell' -PassThru -RedirectStandardError "$env:TEMP\putter.log"
Start-Sleep 20
Get-Content "$env:TEMP\putter.log"
$putter.Refresh()
if ($putter.HasExited) { throw "Putter ended with $($putter.ExitCode)" }
Write-Output "window: '$($putter.MainWindowTitle)', memory: $([int]($putter.WorkingSet64 / 1MB)) MB"
if (-not $putter.MainWindowHandle) { throw 'no window' }
Write-Output 'programs started by Putter:'
Get-CimInstance Win32_Process -Filter "ParentProcessId=$($putter.Id)" | ForEach-Object { $_.Name }
# A second start hands over to the first and ends.
$second = Start-Process "$app\putter.exe" -PassThru
if (-not $second.WaitForExit(10000)) { throw 'the second start did not end' }
Stop-Process -Id $putter.Id
