# Checks an installer the way a user meets it: installs it for this user, tests the app and watches it at rest, installs again
# over the running app, removes it, and lists what is left. The counterpart of ../macos/check.sh.
#
# For test machines: it removes the app at the end, and the connection check needs an administrator. The app only works on a
# scratch folder, never opens a microphone and plays nothing.
#   powershell -ExecutionPolicy Bypass -File packaging\windows\check.ps1 -Setup out\voice-changer-0.1.0-x64-....exe
param(
    [Parameter(Mandatory)] [string] $Setup,
    [int] $Seconds = 30,
    [string] $Report = 'out\windows-check',
    [string] $Sound = ''   # a WAV file to open with the app
)
$ErrorActionPreference = 'Stop'
$Setup = (Resolve-Path $Setup).Path
New-Item -ItemType Directory -Force $Report | Out-Null
$Report = (Resolve-Path $Report).Path
$dir = "$env:LOCALAPPDATA\Programs\Voice Changer"
$exe = "$dir\voice-changer.exe"
$own = "$env:LOCALAPPDATA\Voice Changer"
$scratch = Join-Path ([IO.Path]::GetTempPath()) 'voice-changer-check'
if (Test-Path $scratch) { Remove-Item $scratch -Recurse -Force }
$wrong = 0

function Check([string] $what, $ok, $more = '') {
    $line = "  {0}  {1}{2}" -f $(if ($ok) { 'ok   ' } else { 'WRONG' }), $what, $(if ("$more") { ": $more" })
    if (-not $ok) { $script:wrong++ }
    Write-Host $line
    Add-Content "$Report\result.txt" $line -Encoding UTF8
}
function Note([string] $text) { Write-Host $text; Add-Content "$Report\result.txt" $text -Encoding UTF8 }
# Starts a program and gives its end code, or nothing if it did not end in time.
function Run([string] $file, [string[]] $words, [int] $limit = 180, [string] $says = '') {
    $more = @{}
    if ($words) { $more.ArgumentList = $words }
    if ($says) { $more.RedirectStandardOutput = $says; $more.RedirectStandardError = "$says.errors" }
    $p = Start-Process $file -PassThru @more
    $null = $p.Handle   # or the end code can stay empty
    if (-not $p.WaitForExit($limit * 1000)) { $p.Kill(); return $null }
    $p.ExitCode
}
# Seconds until a program has ended, or nothing. What it waits for goes to the report, if the debugger of the Windows SDK is there.
function Wait-End($p, [int] $limit = 20) {
    $from = Get-Date
    if ($p.WaitForExit(5000)) { return [math]::Round(((Get-Date) - $from).TotalSeconds, 1) }
    $cdb = "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe"
    if (Test-Path $cdb) { & $cdb -p $p.Id -pv -c '~*k; qd' 2>&1 | Out-File "$Report\waits-$(Get-Date -Format HHmmss).txt" -Encoding utf8 }
    if ($p.WaitForExit($limit * 1000)) { return [math]::Round(((Get-Date) - $from).TotalSeconds, 1) }
}
# Ends the app the way its installer does, through the window that nobody sees. Gives the seconds that took, or nothing.
Add-Type -Namespace VoiceChanger -Name Door -MemberDefinition '[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t); [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr w, uint m, IntPtr a, IntPtr b);'
function Stop-Politely($p) {
    $door = [VoiceChanger.Door]::FindWindow('dev.voicechanger.app', [NullString]::Value)
    if ($door -eq 0) { Note '    there is no door'; $p.Kill(); return }
    [VoiceChanger.Door]::PostMessage($door, 0x10, 0, 0) | Out-Null
    Wait-End $p
}
function Quoted([string] $s) { '"' + $s + '"' }
$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER'

# ---- install ----
Note "$(Split-Path $Setup -Leaf), $((Get-CimInstance Win32_OperatingSystem).Caption) build $((Get-CimInstance Win32_OperatingSystem).BuildNumber), session $((Get-Process -Id $PID).SessionId)"
$began = Get-Date
$code = Run $Setup ($silent + "/LOG=$(Quoted "$Report\install.log")") 600
Check 'installs without a question' ($code -eq 0) "end code $code after $([int]((Get-Date) - $began).TotalSeconds) s"
if (-not (Test-Path $exe)) { Get-Content "$Report\install.log" -Tail 40; throw 'Nothing was installed.' }
$files = Get-ChildItem $dir -Recurse -File
$files | ForEach-Object { "{0,12:N0}  {1}" -f $_.Length, $_.FullName.Substring($dir.Length + 1) } | Set-Content "$Report\files.txt" -Encoding UTF8
Note ("{0} files, {1:N0} MB in {2}" -f $files.Count, (($files | Measure-Object Length -Sum).Sum / 1MB), $dir.Replace($env:USERPROFILE, '~'))
$entry = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\dev.voicechanger.app_is1' -ErrorAction SilentlyContinue
Check "is in the list of apps" ($entry -and $entry.DisplayVersion) "$($entry.DisplayName), $($entry.DisplayVersion), by $($entry.Publisher)"
Check 'is in the Start menu' (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Voice Changer.lnk")
$about = (Get-Item $exe).VersionInfo
Check 'says what it is' ($about.ProductName -eq 'Voice Changer' -and $about.FileVersion) "$($about.FileDescription), $($about.FileVersion), $($about.LegalCopyright)"

# What each program and library needs: beside it, or part of every Windows. Microsoft's C++ runtime is no part of Windows.
$dumpbin = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -find 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe' | Select-Object -Last 1
if ($dumpbin) {
    foreach ($f in Get-ChildItem $dir -File | Where-Object Extension -in '.exe', '.dll' | Where-Object Name -notlike 'unins*') {
        $needs = (& $dumpbin /nologo /dependents $f.FullName) -match '^\s+\S+\.dll\s*$' | ForEach-Object { $_.Trim() } | Select-Object -Unique
        $foreign = $needs | Where-Object { -not (Test-Path "$dir\$_") -and ($_ -match '^(msvcp|vcruntime|concrt|vcomp|ucrtbased)' -or ($_ -notlike 'api-ms-*' -and -not (Test-Path "$env:SystemRoot\System32\$_"))) }
        Check "$($f.Name) finds its libraries on every PC" (-not $foreign) ($foreign -join ', ')
        Add-Content "$Report\files.txt" "$($f.Name) needs $($needs -join ', ')"
    }
}
$text = [Text.Encoding]::GetEncoding(28591)
foreach ($f in $exe, "$dir\onnxruntime.dll") {
    $inside = $text.GetString([IO.File]::ReadAllBytes($f))
    Check "nothing in $(Split-Path $f -Leaf) reports to Microsoft" (-not ($inside.Contains('events.data.microsoft') -or $inside.Contains('OneCollector')))
    Check "no path of a home folder in $(Split-Path $f -Leaf)" (-not ($inside -match 'C:\\Users\\(?!Public|Default)\w+'))  $(if ($Matches) { $Matches[0] })
}

# ---- the app's own test, also in the user's real folders ----
$code = Run $exe '--self-test' 60 "$Report\self-test.txt"
Get-Content "$Report\self-test.txt" | ForEach-Object { Note "    $($_.Replace($env:USERPROFILE, '~'))" }
Check 'the app finds all its parts' ($code -eq 0) "end code $code"

# ---- at rest ----
# Windows writes down every connection that a program makes, also a short one.
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')
$filter = '{0CCE9226-69AE-11D9-BED3-505054503030}'   # Filtering Platform Connection, in every language
if ($admin) { auditpol /set /subcategory:"$filter" /success:enable /failure:enable | Out-Null }
$from = Get-Date
$app = Start-Process $exe -ArgumentList '--background', '--data', (Quoted $scratch) -PassThru
$null = $app.Handle
# In the background it loads no voice engine and measures nothing for three minutes. Quiet for ten seconds is rest.
$quiet = 0
$last = 0.0
while ($quiet -lt 5 -and ((Get-Date) - $from).TotalMinutes -lt 10 -and -not $app.HasExited) {
    Start-Sleep 2
    $app.Refresh()
    $now = $app.TotalProcessorTime.TotalSeconds
    $quiet = if ($now - $last -lt 0.05) { $quiet + 1 } else { 0 }
    $last = $now
}
Check 'the first start comes to rest' ($quiet -ge 5) ("after {0:N0} s, {1:N0} s of processor time" -f ((Get-Date) - $from).TotalSeconds, $last)
$open = @()
$rest = Get-Date
while (((Get-Date) - $rest).TotalSeconds -lt $Seconds -and -not $app.HasExited) {
    $open += Get-NetTCPConnection -OwningProcess $app.Id -ErrorAction SilentlyContinue
    $open += Get-NetUDPEndpoint -OwningProcess $app.Id -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
}
$app.Refresh()
Check "still runs after $Seconds s in the background" (-not $app.HasExited) $(if ($app.HasExited) { "end code $($app.ExitCode)" })
if (-not $app.HasExited) {
    $used = $app.TotalProcessorTime.TotalSeconds - $last
    Check 'uses no processor at rest' ($used -lt 0.01 * $Seconds) ("{0:N3} s in {1} s; {2:N0} MB, {3} threads, {4} handles" -f $used, $Seconds, ($app.PrivateMemorySize64 / 1MB), $app.Threads.Count, $app.HandleCount)
    $loaded = $app.Modules | Where-Object ModuleName -match '^(onnxruntime|DirectML|msvcp\d|vcruntime|d3d12|d3d10warp|dxcompiler|d3dcompiler)' | ForEach-Object { "$($_.ModuleName) $($_.FileVersionInfo.ProductVersion)$(if ($_.FileName -like "$dir*") { ' (ours)' })" }
    Note "    libraries: $($loaded -join ', ')"
    $strange = $app.Modules | Where-Object ModuleName -match '^(onnxruntime|DirectML|msvcp\d|vcruntime)' | Where-Object FileName -notlike "$dir*" | ForEach-Object FileName
    Check 'uses its own copies of the libraries' (-not $strange) ($strange -join ', ')
    $took = Stop-Politely $app
    Check 'ends at once' ($null -ne $took -and $took -lt 3 -and $app.ExitCode -eq 0) $(if ($null -ne $took) { "end code $($app.ExitCode) after $took s" } else { 'still running' })
}
if (-not $app.HasExited) { $app.Kill() }
Check 'opens no connection' (-not $open) (($open | ForEach-Object { "$($_.LocalAddress):$($_.LocalPort) $($_.RemoteAddress)" } | Select-Object -Unique) -join ', ')
Check 'loads no voice engine while it is hidden' (-not (Test-Path "$scratch\cache\tuning.json"))

# ---- the start-up test, which begins when the window is there ----
$notes = "$scratch\cache\tuning.json"
# What it has found out: nothing yet, that it has begun, or the answer.
function Measured { if (Test-Path $notes) { try { if ((Get-Content -Raw $notes | ConvertFrom-Json).tuning) { 'done' } else { 'begun' } } catch { 'begun' } } else { 'nothing' } }
function Wait-Measured($app, $what, $minutes) { $from = Get-Date; while ((Measured) -notin $what -and ((Get-Date) - $from).TotalMinutes -lt $minutes -and -not $app.HasExited) { Start-Sleep -Milliseconds 500 }; ((Get-Date) - $from).TotalSeconds }
# Somebody quits in the middle of it. Without a graphics card a picture takes seconds, and the app finishes the ones it has begun.
$app = Start-Process $exe -ArgumentList '--data', (Quoted $scratch) -PassThru
$null = $app.Handle
$null = Wait-Measured $app @('begun', 'done') 4
Start-Sleep 2
$then = Measured
taskkill /PID $app.Id | Out-Null
$took = Wait-End $app 60
Check 'ends in the middle of the start-up test' ($then -eq 'begun' -and $null -ne $took -and $app.ExitCode -eq 0) $(if ($null -ne $took) { "the test was: $then; end code $($app.ExitCode) after $took s" } else { 'still running' })
if (-not $app.HasExited) { $app.Kill() }
$app = Start-Process $exe -ArgumentList '--data', (Quoted $scratch) -PassThru
$null = $app.Handle
$waited = Wait-Measured $app @('done') 8
Check 'the voice engine opened and was tested' ((Measured) -eq 'done') ("{0:N0} s after the start" -f $waited)
Copy-Item $notes $Report -ErrorAction SilentlyContinue
$open = @(Get-NetTCPConnection -OwningProcess $app.Id -ErrorAction SilentlyContinue) + @(Get-NetUDPEndpoint -OwningProcess $app.Id -ErrorAction SilentlyContinue)
Check 'opens no connection with an engine either' (-not $open)
taskkill /PID $app.Id | Out-Null
if ($null -eq (Wait-End $app 60)) { $app.Kill() }

# ---- a second start with a file belongs to the first one ----
$app = Start-Process $exe -ArgumentList '--background', '--data', (Quoted $scratch) -PassThru
$null = $app.Handle
Start-Sleep 5
if ($Sound) {
    $code = Run $exe @('--data', (Quoted $scratch), (Quoted (Resolve-Path $Sound).Path)) 30
    Start-Sleep 10
    Check 'a second start hands its file to the first' ($code -eq 0 -and (Get-ChildItem "$scratch\takes" -ErrorAction SilentlyContinue)) "end code $code"
}

# ---- a new version over the running app ----
$code = Run $Setup ($silent + "/LOG=$(Quoted "$Report\again.log")") 600
$gone = $app.WaitForExit(1000)
Check 'the installer ends the running app and replaces it' ($code -eq 0 -and $gone) "end codes: installer $code, app $(if ($gone) { $app.ExitCode } else { 'still running' })"
if (-not $gone) { $app.Kill() }

if ($admin) {
    Start-Sleep 2
    $lines = @(Get-WinEvent -FilterHashtable @{ LogName = 'Security'; Id = 5031, 5152, 5154, 5155, 5156, 5157, 5158, 5159; StartTime = $from } -ErrorAction SilentlyContinue)
    $ours = @($lines | Where-Object Message -like '*voice-changer.exe*')
    auditpol /set /subcategory:"$filter" /success:disable /failure:disable | Out-Null
    Check "Windows' own record says the same" ($lines.Count -gt 0 -and $ours.Count -eq 0) "$($lines.Count) entries of other programs, $($ours.Count) of this one"
    $ours | Select-Object -First 5 | ForEach-Object { Note $_.Message }
} else { Note "    not an administrator: Windows' own record of connections was not looked at" }

# ---- what it wrote ----
foreach ($f in Get-ChildItem $scratch -Recurse -File -ErrorAction SilentlyContinue) { Add-Content "$Report\files.txt" ("scratch: {0,12:N0}  {1}" -f $f.Length, $f.FullName.Substring($scratch.Length + 1)) }
if (Test-Path "$scratch\logs\log.txt") { Copy-Item "$scratch\logs\*.txt" $Report; Get-Content "$scratch\logs\log.txt" | ForEach-Object { Note "    $_" } } else { Check 'there is a log' $false }
Check 'nothing crashed' (-not (Get-ChildItem "$scratch\logs", "$own\logs" -Filter 'crash*' -ErrorAction SilentlyContinue))
if (Test-Path "$Report\tuning.json") {
    $t = (Get-Content -Raw "$Report\tuning.json" | ConvertFrom-Json).tuning
    $t.measured | ForEach-Object { Note ("    measured: {0} {1}, {2} threads: half of the blocks under {3:N0} ms, 19 of 20 under {4:N0} ms, of {5} ms" -f $_.networks, $_.size, $_.threads, $_.p50, $_.p95, $_.block) }
    $t.refused | ForEach-Object { Note "    not used: $_" }
    $t.plans | ForEach-Object { Note "    plan: $($_.networks) $($_.size), $($_.threads) threads, wait $($_.wait)" }
}

# ---- in sight, and closed like any program ----
$app = Start-Process $exe -ArgumentList '--data', (Quoted $scratch) -PassThru
$null = $app.Handle
Start-Sleep 20
try {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $all = [Windows.Forms.SystemInformation]::VirtualScreen
    $picture = New-Object Drawing.Bitmap $all.Width, $all.Height
    [Drawing.Graphics]::FromImage($picture).CopyFromScreen($all.Location, [Drawing.Point]::Empty, $all.Size)
    $picture.Save("$Report\screen.png")
} catch { Note "    no picture of the screen: $_" }
$app.Refresh()
Check 'shows its window' (-not $app.HasExited -and $app.MainWindowHandle -ne 0) "$($app.MainWindowTitle)"
taskkill /PID $app.Id | Out-Null   # asks, without force
# Without a graphics card a picture takes seconds, and the app finishes the ones it has begun.
$took = Wait-End $app 60
Check 'ends when its window is closed' ($null -ne $took -and $app.ExitCode -eq 0) $(if ($null -ne $took) { "end code $($app.ExitCode) after $took s" } else { 'still running' })
if (-not $app.HasExited) { $app.Kill() }

# ---- remove, also while it runs ----
$app = Start-Process $exe -ArgumentList '--background' -PassThru   # this time in the user's real folders
$null = $app.Handle
Start-Sleep 5
Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' 'Voice Changer' (Quoted $exe)   # as the app does when it opens at login
$code = Run "$dir\unins000.exe" ('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$(Quoted "$Report\remove.log")") 120
# It finishes in a copy of itself, after the first process has ended.
foreach ($i in 1..40) { if (-not (Test-Path $dir)) { break }; Start-Sleep 1 }
Check 'is removed while it runs' ($code -eq 0 -and $app.WaitForExit(1000)) "end code $code"
Get-Content "$own\logs\log.txt" -ErrorAction SilentlyContinue | ForEach-Object { Note "    $_" }
if (-not $app.HasExited) { $app.Kill() }
Check 'nobody had to be stopped by force' (-not (Select-String -Path "$Report\remove.log" -Pattern 'stopped by force'))
Check 'leaves no program files' (-not (Test-Path $dir)) ((Get-ChildItem $dir -Recurse -ErrorAction SilentlyContinue | ForEach-Object Name) -join ', ')
$keys = 'HKCU:\Software\Classes\Applications\voice-changer.exe', 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\dev.voicechanger.app_is1' | Where-Object { Test-Path $_ }
Check 'leaves nothing in the registry' (-not $keys -and -not (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run').'Voice Changer') ($keys -join ', ')
Check 'leaves nothing in the Start menu' (-not (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Voice Changer.lnk"))
Note 'left on purpose, because nobody was asked about takes and settings:'
Get-ChildItem $own -Recurse -File -ErrorAction SilentlyContinue | ForEach-Object { Note ("    {0,10:N0}  {1}" -f $_.Length, $_.FullName.Replace($env:USERPROFILE, '~')) }
if (-not (Test-Path $own)) { Note '    nothing' }
Remove-Item $scratch -Recurse -Force -ErrorAction SilentlyContinue
Note $(if ($wrong) { "$wrong things are wrong" } else { 'all is well' })
exit $wrong
