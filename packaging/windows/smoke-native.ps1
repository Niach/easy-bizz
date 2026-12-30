# Installs the setup .exe silently, starts the app, saves a screenshot and
# uninstalls it again. Usage: smoke-native.ps1 <setup.exe> <screenshot.png>
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Screenshot)
$ErrorActionPreference = 'Stop'

$p = Start-Process $Setup -ArgumentList '/S' -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "setup exited with $($p.ExitCode)" }
$dir = "$env:LOCALAPPDATA\Programs\easy-bizz"

# It reads a scanned invoice, in the process of its own it uses for that.
$job = New-TemporaryFile; $answer = New-TemporaryFile
$scan = [IO.File]::ReadAllBytes((Join-Path $PSScriptRoot '..\..\crates\docread\tests\files\s_a_gut.pdf'))
[IO.File]::WriteAllBytes($job, [Text.Encoding]::ASCII.GetBytes("{`"Suggest`":{}}`n") + $scan)
$reader = Start-Process "$dir\easy-bizz.exe" -ArgumentList 'read-document' -PassThru -Wait `
  -RedirectStandardInput $job -RedirectStandardOutput $answer
$read = Get-Content $answer -Raw
if ($reader.ExitCode -ne 0 -or $read -notlike '{"Suggestion":*"number":{"value":"R-2841"*') { throw "the scan was not read: $read" }
Write-Host 'reads scans'

$app = Start-Process "$dir\easy-bizz.exe" -PassThru
try {
  foreach ($i in 1..60) {
    Start-Sleep -Milliseconds 500
    $app.Refresh()
    if ($app.HasExited) { throw "the app exited with $($app.ExitCode)" }
    if ($app.MainWindowHandle -ne 0) { break }
  }
  if ($app.MainWindowHandle -eq 0) { throw 'no window after 30 s' }
  Start-Sleep -Seconds 10
  $app.Refresh()
  if ($app.HasExited) { throw "the app exited with $($app.ExitCode)" }
  Write-Host "window: '$($app.MainWindowTitle)'"

  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  New-Item -ItemType Directory -Force (Split-Path $Screenshot) | Out-Null
  $bmp.Save($Screenshot, [System.Drawing.Imaging.ImageFormat]::Png)
}
finally {
  if (-not $app.HasExited) { $app.Kill(); $app.WaitForExit() }
}

# `_?=`: the uninstaller runs in place, so that -Wait waits for it.
Start-Process "$dir\uninstall.exe" -ArgumentList '/S', "_?=$dir" -Wait
if (Test-Path "$dir\easy-bizz.exe") { throw 'the uninstaller left the app behind' }
Write-Host 'OK'
