<#
.SYNOPSIS
    Proves the Windows audio backend on a real PC or on a CI runner with a virtual cable.
.DESCRIPTION
    Real outputs receive digital silence only and no real microphone is opened. If a virtual cable is
    installed, a quiet tone goes through it; for that, Windows must allow desktop apps to use the
    microphone. One test uses the default output exclusively, which interrupts other programs for
    about three seconds.

    Needs Rust with the MSVC build tools. Downloads and installs nothing except crates.
.PARAMETER Require
    What must be present instead of being skipped: "output", "cable", or both. For CI.
.PARAMETER Disturb
    Also restarts the audio service and, if there is one, disables and enables the virtual cable
    while audio runs. Needs an administrator. Meant for CI: every program on the PC loses sound for
    a moment.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File crates\vc-audio\scripts\windows-check.ps1
.EXAMPLE
    powershell -File crates\vc-audio\scripts\windows-check.ps1 -Require output,cable -Disturb
#>
param(
    [string[]] $Require = @(),
    [switch] $Disturb,
    [switch] $OnlyRecovery,   # with -Disturb: skip everything else
    [string] $Log = "windows-check.log"
)

$ErrorActionPreference = "Continue"
$root = Resolve-Path (Join-Path $PSScriptRoot "..\..\..")
Push-Location $root
$env:VC_AUDIO_REQUIRE = $Require -join ","
$results = [ordered]@{}
Set-Content -Path $Log -Value "" -Encoding UTF8

# One line or many, to the screen and to the log.
function Say {
    process {
        Write-Host $_
        Add-Content -Path $Log -Value "$_" -Encoding UTF8
    }
}

function Step([string] $name, [scriptblock] $run) {
    "`n== $name ==" | Say
    $global:LASTEXITCODE = 0
    # Error lines of programs are text here, not PowerShell errors.
    & $run 2>&1 | ForEach-Object { "$_" } | Say
    $script:results[$name] = ($global:LASTEXITCODE -eq 0)
}

$os = Get-CimInstance Win32_OperatingSystem
"$($os.Caption) build $($os.BuildNumber), $env:PROCESSOR_ARCHITECTURE" | Say
Get-Service AudioEndpointBuilder, Audiosrv | ForEach-Object { "$($_.Name): $($_.Status)" } | Say

Step "build" { cargo build --release -p vc-audio --bin vc-audio-tool }
if (-not $results["build"]) { Pop-Location; exit 1 }
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
$tool = Join-Path $target "release\vc-audio-tool.exe"

$haveOutput = -not (& $tool devices | Select-String -Quiet "default output: None")
$haveCable = [bool](& $tool devices | Select-String -Quiet "usable without asking: [1-9]")
Step "devices" { & $tool devices }
if (-not $OnlyRecovery) {
    Step "logic and simulation" { cargo test --release -p vc-audio }
    Step "live tests" { cargo test --release -p vc-audio --test windows_live -- --ignored --test-threads=1 --nocapture }
}
if ($haveOutput -and -not $OnlyRecovery) {
    Step "silence, all buffer sizes" { & $tool silence 2 }
    # The session checks every sample of 20 s for clicks, with a 10 ms and a 40 ms engine block.
    Step "session, 10 ms blocks" { & $tool session 20 480 }
    Step "session, 40 ms blocks" { & $tool session 20 1920 }
    Step "open and close" { & $tool cycle 30 }
}
if ($haveCable -and -not $OnlyRecovery) { Step "virtual cable" { & $tool cable 10 } }

if ($Disturb -and $haveOutput) {
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $admin) {
        "-Disturb needs an administrator" | Say
        $results["recovery"] = $false
    } else {
        # The tool passes if it saw changes and plays again at the end.
        Step "recovery from a restarted service and a removed device" {
            $out = Join-Path $env:TEMP "vc-hotplug.txt"
            # Three losses: the playing device, the audio service, and the playing device again.
            $p = Start-Process $tool -ArgumentList "hotplug", "50", "3" -PassThru -NoNewWindow -RedirectStandardOutput $out
            $null = $p.Handle   # keeps the exit code available
            function Stamp([string] $what) { "$((Get-Date).ToUniversalTime().ToString('HH:mm:ss'))  $what" }
            # Switches the default output off for six seconds. That is the device the tool plays to.
            function Unplug-Playing {
                $line = & $tool devices | Select-String "^default output: Some"
                $id = [regex]::Match("$line", '\{0\.0\.0\.0+\}\.\{[0-9a-f-]+\}').Value
                Stamp "switching the playing device off: $id"
                pnputil /disable-device "SWD\MMDEVAPI\$id"
                Start-Sleep 2
                Stamp "a new program now sees:"
                & $tool devices | Select-String "^\S.*\[|^default output" | ForEach-Object { "    $_" }
                Start-Sleep 4
                pnputil /enable-device "SWD\MMDEVAPI\$id"
                Stamp "switched on again"
                Start-Sleep 5
            }
            try {
                Start-Sleep 5
                Unplug-Playing
                Stamp "restarting the audio service"
                Restart-Service Audiosrv -Force
                Start-Sleep 7
                Unplug-Playing
            } catch {
                "the disturbance itself failed: $_"
            }
            $p.WaitForExit()
            Get-Content $out
            $global:LASTEXITCODE = $p.ExitCode
        }
    }
}

"`nResult (details in $Log)" | Say
$results.GetEnumerator() | ForEach-Object { "{0,-55} {1}" -f $_.Key, $(if ($_.Value) { "ok" } else { "FAILED" }) } | Say
$failed = @($results.Values | Where-Object { -not $_ }).Count
Pop-Location
exit [int]($failed -gt 0)
