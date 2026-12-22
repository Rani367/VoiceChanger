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
    [ValidateSet('', 'recovery', 'cable', 'sweep')] [string] $Only = '',   # skip everything else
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
if (-not $Only) {
    Step "logic and simulation" { cargo test --release -p vc-audio }
    Step "live tests" { cargo test --release -p vc-audio --test windows_live -- --ignored --test-threads=1 --nocapture }
}
if ($haveOutput -and -not $Only) {
    Step "silence, all buffer sizes" { & $tool silence 2 }
    # The session checks every sample of 20 s for clicks, with a 10 ms and a 40 ms engine block.
    Step "session, 10 ms blocks" { & $tool session 20 480 }
    Step "session, 40 ms blocks" { & $tool session 20 1920 }
    Step "open and close" { & $tool cycle 30 }
}
if ($haveCable -and $Only -eq 'sweep') { Step "virtual cable, many openings" { & $tool cable-sweep 15 6 } }
if ($haveCable -and $Only -in '', 'cable') {
    # A minute each: one lost block in ten seconds is easily missed, and listeners would hear it.
    foreach ($frames in 128, 256, 480) { Step "virtual cable, $frames frames" { & $tool cable 60 $frames } }
}

if ($Disturb -and $haveOutput -and $Only -in '', 'recovery') {
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $admin) {
        "-Disturb needs an administrator" | Say
        $results["recovery"] = $false
    } else {
        # The tool passes if it saw changes and plays again at the end.
        Step "recovery from a restarted service and a removed device" {
            $out = Join-Path $env:TEMP "vc-hotplug.txt"
            # What "Disable" in the Sound control panel calls. Undocumented, so for this test only.
            # pnputil is no substitute: Windows keeps offering the endpoint and streams play on.
            Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
[ComImport, Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9")] class PolicyConfigClient {}
[ComImport, Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IPolicyConfig {
    void a(); void b(); void c(); void d(); void e(); void f(); void g(); void h(); void i(); void j(); void k();
    [PreserveSig] int SetEndpointVisibility([MarshalAs(UnmanagedType.LPWStr)] string id, [MarshalAs(UnmanagedType.Bool)] bool visible);
}
public static class SoundPanel {
    public static int Show(string id, bool visible) { return ((IPolicyConfig)new PolicyConfigClient()).SetEndpointVisibility(id, visible); }
}
"@
            $begin = Get-Date
            $p = Start-Process $tool -ArgumentList "hotplug", "50", "3" -PassThru -NoNewWindow -RedirectStandardOutput $out
            $null = $p.Handle   # keeps the exit code available
            $script:marks = [ordered]@{}
            function Mark([string] $what) {
                $script:marks[$what] = ((Get-Date) - $begin).TotalSeconds
                "{0,7:n2} s  {1}" -f $script:marks[$what], $what
            }
            # Disables the default output for six seconds. That is the device the tool plays to.
            function Disable-Playing([string] $when) {
                $line = & $tool devices | Select-String "^default output: Some"
                $id = [regex]::Match("$line", '\{0\.0\.0\.0+\}\.\{[0-9a-f-]+\}').Value
                Mark "device disabled $when"
                "    $id, result $([SoundPanel]::Show($id, $false))"
                Start-Sleep 2
                $seen = & $tool devices | Select-String "^\S.*\[|^default output"
                $seen | ForEach-Object { "    a new program sees $_" }
                if ($seen -match [regex]::Escape($id)) { throw "Windows still offers the device, so this proves nothing" }
                Start-Sleep 4
                "    enabled again, result $([SoundPanel]::Show($id, $true))"
                Start-Sleep 5
            }
            $fair = $false
            try {
                Start-Sleep 5
                Disable-Playing "before the restart"
                Mark "audio service restarted"
                Restart-Service Audiosrv -Force
                Start-Sleep 7
                Disable-Playing "after the restart"
                $fair = $true
            } catch {
                "the disturbance itself failed: $_"
            }
            $p.WaitForExit()
            $said = Get-Content $out
            $said
            # Every disturbance needs its own reaction. A stream that closes and comes back before anything
            # has to be announced is the best one. The two clocks differ by the start of the tool.
            $noticed = foreach ($m in $script:marks.GetEnumerator()) {
                $at = $said | Select-String '^\s*([\d.]+) s  (?:notice Output|stream )' | ForEach-Object { [double]$_.Matches[0].Groups[1].Value } |
                    Where-Object { $_ -gt $m.Value - 1 -and $_ -lt $m.Value + 4 } | Select-Object -First 1
                Write-Host ("{0}: {1}" -f $m.Key, $(if ($at) { "noticed at $at s" } else { "NOT NOTICED" }))
                [bool]$at
            }
            $global:LASTEXITCODE = [int](-not ($fair -and $p.ExitCode -eq 0 -and $noticed -notcontains $false))
        }
    }
}

"`nResult (details in $Log)" | Say
$results.GetEnumerator() | ForEach-Object { "{0,-55} {1}" -f $_.Key, $(if ($_.Value) { "ok" } else { "FAILED" }) } | Say
$failed = @($results.Values | Where-Object { -not $_ }).Count
Pop-Location
exit [int]($failed -gt 0)
