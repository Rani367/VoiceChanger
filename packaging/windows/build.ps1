# Builds the program and its installer on Windows. The counterpart of ../macos/bundle.sh. Installs nothing.
# GitHub runs it for every change (.github/workflows/windows-app.yml); docs/windows-first-hour.md is about using the result.
#
#   powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1             one installer with everything in it
#   powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -Beside     a small one, for a folder "models" beside it
#
# Needs Rust, Visual Studio (or its Build Tools) with C++, and Inno Setup 6.7.
# -Runtime   folder with onnxruntime.dll (with DirectML, without Microsoft's usage reports) and DirectML.dll. The workflow
#            "onnxruntime" makes it: gh run download --name onnxruntime-windows-x64 --dir vendor\onnxruntime\windows-x64
# -Models    folder with manifest.json, as tools\ml\app\assemble.py or tools\ml\pc\stand_in.py makes it
# -Beside    leaves the voices out: the installer takes them from a folder "models" that lies beside it
# -Label     goes into the file's name and into the name in Windows' list of apps, for example test-build
# -Tools     also builds the programs that measure a computer, into out\windows-tools
param(
    [string] $Runtime,
    [string] $Models,
    [switch] $Beside,
    [ValidatePattern('^[a-z0-9-]*$')] [string] $Label = '',
    [switch] $Tools,
    [switch] $NoBuild,
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')] [string] $Target = 'x86_64-pc-windows-msvc'
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$arch = if ($Target -like 'aarch64*') { 'arm64' } else { 'x64' }
if (-not $Runtime) { $Runtime = "$root\vendor\onnxruntime\windows-$arch" }
if (-not $Models) { $Models = "$root\models\app" }
$out = Join-Path $root 'out'
$release = "$root\target\$Target\release"
New-Item -ItemType Directory -Force $out | Out-Null

function Find-VisualStudio([string] $what) {
    $where = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $where) { & $where -latest -products * -find $what | Sort-Object | Select-Object -Last 1 }
}
# Reads a program as text, for looking into it.
function Read-Text([string] $path) { [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($path)) }

# ---- the library that runs the voices ----
foreach ($f in 'onnxruntime.dll', 'DirectML.dll') { if (-not (Test-Path "$Runtime\$f")) { throw "$Runtime\$f is missing." } }
$text = Read-Text "$Runtime\onnxruntime.dll"
# The same words in two bytes per letter.
foreach ($word in 'events.data.microsoft', 'OneCollector') {
    if ($text.Contains($word) -or $text.Contains(($word.ToCharArray() -join "`0"))) { throw "This onnxruntime.dll reports to Microsoft ($word). Use the one of the workflow onnxruntime." }
}
if (-not $text.Contains('DmlExecutionProvider')) { throw 'This onnxruntime.dll was built without DirectML.' }
$text = $null

# ---- the program ----
if (-not $NoBuild) {
    # No path with your name in the program, and no need for Microsoft's C++ runtime: only the library needs that.
    $flags = "--remap-path-prefix=$env:USERPROFILE=home", "--remap-path-prefix=$root=app", '-Ctarget-feature=+crt-static'
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
    $env:VC_PACKED = '1'
    Push-Location $root
    try {
        cargo build --release --locked --package voice-changer --bin voice-changer --target $Target
        if ($LASTEXITCODE -ne 0) { throw 'The program was not built.' }
        if ($Tools) {
            cargo build --release --locked --package vc-voice --example voice_changer --example convert_live --target $Target
            if ($LASTEXITCODE -ne 0) { throw 'The tools were not built.' }
            cargo build --release --locked --package vc-audio --bin vc-audio-tool --target $Target
            if ($LASTEXITCODE -ne 0) { throw 'The tools were not built.' }
            # A test is a program, too. Cargo tells where it put it.
            $said = cargo test --no-run --release --locked --package vc-voice --test graphics --target $Target --message-format json
            if ($LASTEXITCODE -ne 0) { throw 'The tools were not built.' }
            $cards = ($said | ConvertFrom-Json | Where-Object { $_.executable -and $_.target.name -eq 'graphics' }).executable
        }
    } finally {
        Pop-Location
        Remove-Item Env:CARGO_ENCODED_RUSTFLAGS, Env:VC_PACKED
    }
}
if ((Read-Text "$release\voice-changer.exe").Contains($env:USERPROFILE)) { throw 'The program contains the path of your home folder.' }

# ---- everything that lies beside the program ----
$parts = Join-Path $out "windows-$arch"
if (Test-Path -LiteralPath $parts) { Remove-Item -LiteralPath $parts -Recurse }
New-Item -ItemType Directory $parts | Out-Null
Copy-Item "$Runtime\onnxruntime.dll", "$Runtime\DirectML.dll" $parts
foreach ($f in 'LICENSE', 'ThirdPartyNotices.txt') { if (Test-Path "$Runtime\$f") { Copy-Item "$Runtime\$f" "$parts\onnxruntime-$f" } }
# Microsoft's C++ runtime, which a new PC may not have. Its licence allows these files beside a program.
$dumpbin = Find-VisualStudio "VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe"
$needs = if ($dumpbin) { (& $dumpbin /nologo /dependents "$parts\onnxruntime.dll") -match '^\s+\S+\.dll\s*$' | ForEach-Object { $_.Trim() } } else { @() }
if (-not $needs) { throw 'dumpbin of Visual Studio cannot read onnxruntime.dll.' }
foreach ($dll in $needs -match '^(msvcp|vcruntime|concrt|vcomp)') {
    $from = Find-VisualStudio "VC\Redist\MSVC\*\$arch\Microsoft.VC*\$dll"
    if (-not $from) { throw "Visual Studio does not have $dll for other computers." }
    Copy-Item $from $parts
}
"beside the program: $((Get-ChildItem $parts | ForEach-Object Name) -join ', ')"

# ---- the voices: exactly the files that the list names, each with the right content ----
$list = Get-Content -Raw "$Models\manifest.json" | ConvertFrom-Json
$random = $list.about -like 'STAND-IN*'
if ($random -and -not $Beside) { $Label = 'test-build-random-voices' }
if (-not $list.folders) { throw "$Models\manifest.json names no files." }
# The program refuses files that are not on its own list, so an older or newer folder would be of no use.
if (-not $random) {
    $known = Get-ChildItem "$root\crates\vc-voice\src\*\engine.json" | ForEach-Object { [regex]::Matches((Get-Content -Raw $_), '"sha256": *"([0-9a-f]{64})"') } | ForEach-Object { $_.Groups[1].Value }
    $there = $list.folders.files.sha256
    $missing = @($known | Where-Object { $_ -notin $there }).Count
    if ($missing) { throw "$missing files that this version of the program needs are not in $Models. Make the folder again with tools\ml\app\assemble.py." }
}
$staged = Join-Path $out 'windows-models'
if (Test-Path -LiteralPath $staged) { Remove-Item -LiteralPath $staged -Recurse }
if (-not $Beside) {
    foreach ($folder in $list.folders) {
        New-Item -ItemType Directory -Force "$staged\$($folder.folder)" | Out-Null
        foreach ($f in $folder.files) {
            $from = Join-Path $Models "$($folder.folder)\$($f.file)"
            if (-not (Test-Path -LiteralPath $from)) { throw "$from is missing." }
            if ((Get-FileHash -Algorithm SHA256 -LiteralPath $from).Hash -ne $f.sha256) { throw "$from is damaged or another version." }
            # On the same disk the file is only named twice and takes no space.
            try { New-Item -ItemType HardLink -Path "$staged\$($folder.folder)\$($f.file)" -Target $from | Out-Null } catch { Copy-Item -LiteralPath $from "$staged\$($folder.folder)" }
        }
    }
}

# ---- the installer ----
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
$how = "/DArch=$arch", "/DBinDir=$release", "/DParts=$parts", "/DLabel=$Label", "/O$out"
if (-not $Beside) { $how += "/DModels=$staged" } elseif (-not $random) { $how += "/DVoiceBytes=$($list.bytes)" }
& $iscc /Qp @how "$PSScriptRoot\setup.iss"
if ($LASTEXITCODE -ne 0) { throw 'The installer was not built.' }
if ($Tools) {
    $kit = Join-Path $out 'windows-tools'
    New-Item -ItemType Directory -Force $kit | Out-Null
    Copy-Item "$release\examples\voice_changer.exe" "$kit\voice-test.exe"
    Copy-Item "$release\vc-audio-tool.exe" "$kit\sound-test.exe"
    if ($cards) { Copy-Item $cards "$kit\graphics-test.exe" }
}
Get-ChildItem "$out\voice-changer-*.exe" | Sort-Object LastWriteTime | ForEach-Object { "{0}  {1:N0} MB  {2}" -f $_.Name, ($_.Length / 1MB), (Get-FileHash $_).Hash }
