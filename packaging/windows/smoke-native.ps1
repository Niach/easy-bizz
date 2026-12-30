# Installs a published version and the setup .exe over it, starts the app,
# saves a screenshot and uninstalls it again.
# Usage: smoke-native.ps1 <setup.exe> <screenshot.png>
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Screenshot)
$ErrorActionPreference = 'Stop'
$dir = "$env:LOCALAPPDATA\Programs\easy-bizz"
$exe = "$dir\easy-bizz.exe"

# -Wait would also wait for what the setup leaves running.
function Install([string]$File) {
  $p = Start-Process $File -ArgumentList '/S' -PassThru
  $null = $p.Handle # else there is no exit code
  $p.WaitForExit()
  $p.ExitCode
}

# The update from the first version that shops have.
$old = Join-Path ([IO.Path]::GetTempPath()) 'easy-bizz-0.1.1-setup.exe'
Invoke-WebRequest 'https://github.com/Niach/easy-bizz/releases/download/v0.1.1/easy-bizz-0.1.1-x86_64-setup.exe' -OutFile $old
$sum = (Get-FileHash $old -Algorithm SHA256).Hash
if ($sum -ne '78326a32f393045123c939d05a2ef9533bcb71b13d2d2784195d165016855611') { throw "0.1.1 is not what was published: $sum" }
$code = Install $old
if ($code -ne 0) { throw "0.1.1: setup exited with $code" }
$before = (Get-FileHash $exe).Hash

# While the app is open, nothing is replaced.
$app = Start-Process $exe -PassThru
Start-Sleep -Seconds 5
if ($app.HasExited) { throw "0.1.1 exited with $($app.ExitCode)" }
$code = Install $Setup
if ($code -eq 0) { throw 'the setup ran over an open app' }
if ((Get-FileHash $exe).Hash -ne $before) { throw 'the setup changed an open app' }
$app.Kill(); $app.WaitForExit()

$code = Install $Setup
if ($code -ne 0) { throw "setup exited with $code" }
if ((Get-FileHash $exe).Hash -eq $before) { throw 'the setup left the old app' }
$shown = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.niach.easybizz').DisplayVersion
Write-Host "0.1.1 -> $shown"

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
