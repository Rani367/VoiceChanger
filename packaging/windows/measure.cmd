@echo off
rem Measures how this PC copes with the voices, a few minutes, and writes it to "This PC.txt" beside this file.
rem Plays nothing, records nothing, changes nothing and sends nothing. Install the app first.
setlocal
set "APP=%LOCALAPPDATA%\Programs\Voice Changer"
set "REPORT=%~dp0This PC.txt"
if not exist "%APP%\onnxruntime.dll" goto missing
set "VC_ONNXRUNTIME=%APP%\onnxruntime.dll"
set "VC_MODELS=%APP%\models"
set "VC_CACHE=%TEMP%\voice-changer-measure"
rem The answer of an earlier time does not count.
if exist "%VC_CACHE%\tuning.json" del "%VC_CACHE%\tuning.json"

echo Close games and calls, then wait. This takes a few minutes.
echo Voice Changer, measured on %DATE% %TIME%> "%REPORT%"
ver>> "%REPORT%"
powershell -NoProfile -Command "Get-CimInstance Win32_Processor | ForEach-Object { 'processor: {0}, {1} cores, {2} threads' -f $_.Name.Trim(), $_.NumberOfCores, $_.NumberOfLogicalProcessors }; Get-CimInstance Win32_VideoController | ForEach-Object { 'graphics: {0}, driver {1}' -f $_.Name, $_.DriverVersion }; 'memory: {0:N0} GB' -f ((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)">> "%REPORT%"
echo.>> "%REPORT%"
echo == the voice ==>> "%REPORT%"
rem Without the lines that only show how far it is.
"%~dp0tools\voice-test.exe" --test 2>&1 | findstr /v /c:"%%, load">> "%REPORT%"
echo.>> "%REPORT%"
echo == the graphics card ==>> "%REPORT%"
rem The end codes stand last in their lines: a single digit in front of ">>" would say where to write, and vanish.
"%~dp0tools\graphics-test.exe" --nocapture --test-threads 1 --include-ignored how_long the_graph the_engine the_file>> "%REPORT%" 2>&1
>> "%REPORT%" echo end code %ERRORLEVEL%
echo.>> "%REPORT%"
echo == sound devices ==>> "%REPORT%"
"%~dp0tools\sound-test.exe" devices>> "%REPORT%" 2>&1
echo.>> "%REPORT%"
echo == the cable, if there is one ==>> "%REPORT%"
"%~dp0tools\sound-test.exe" cable 10>> "%REPORT%" 2>&1
>> "%REPORT%" echo end code %ERRORLEVEL%
type "%REPORT%"
echo.
echo Written to "%REPORT%".
pause
exit /b 0

:missing
echo Install Voice Changer first, then start this again.
pause
exit /b 1
