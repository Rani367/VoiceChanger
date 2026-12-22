; Installer for Windows, for Inno Setup 6.7. For one user, without administrator rights.
;
; build.ps1 calls it. By hand:
;   ISCC /DArch=x64 /DBinDir=C:\...\release /DParts=C:\... /DModels=C:\... setup.iss
;
; Arch        x64 or arm64
; BinDir      folder with voice-changer.exe
; Parts       folder with everything that lies beside it: onnxruntime.dll, DirectML.dll, Microsoft's C++ runtime, licences
; Models      folder with one folder per voice engine. Without it the installer takes the voices from a folder "models" that
;             lies beside it, and refuses to start without one
; VoiceBytes  the size of that folder
; Label       a word for the names of file and app, for example test-build

#ifndef Arch
  #define Arch "x64"
#endif
#ifndef BinDir
  #error Say where voice-changer.exe is, with /DBinDir=
#endif
#ifndef Parts
  #error Say where onnxruntime.dll and the other libraries are, with /DParts=
#endif
#ifndef Label
  #define Label ""
#endif
#ifndef VoiceBytes
  #define VoiceBytes "620909853"
#endif

; Names come from the same file as everywhere else.
#define Name ""
#define Maker ""
#define Id ""
#define Folder ""
#define Program ""
#define EnvFile FileOpen(SourcePath + "..\app.env")
#if !EnvFile
  #error packaging\app.env cannot be read
#endif
#define Line ""
#sub ReadLine
  #expr Line = FileRead(EnvFile)
  #if Copy(Line, 1, 6) == 'NAME="'
    #expr Name = Copy(Line, 7, Len(Line) - 7)
  #endif
  #if Copy(Line, 1, 7) == 'MAKER="'
    #expr Maker = Copy(Line, 8, Len(Line) - 8)
  #endif
  #if Copy(Line, 1, 4) == 'ID="'
    #expr Id = Copy(Line, 5, Len(Line) - 5)
  #endif
  #if Copy(Line, 1, 8) == 'FOLDER="'
    #expr Folder = Copy(Line, 9, Len(Line) - 9)
  #endif
  #if Copy(Line, 1, 9) == 'PROGRAM="'
    #expr Program = Copy(Line, 10, Len(Line) - 10)
  #endif
#endsub
#for {0; !FileEof(EnvFile); 0} ReadLine
#expr FileClose(EnvFile)
#if Name == "" || Maker == "" || Id == "" || Folder == "" || Program == ""
  #error packaging\app.env lacks a setting
#endif
#define Exe Program + ".exe"
#define Full GetVersionNumbersString(BinDir + "\" + Exe)
; 0.1.0 and not 0.1.0.0
#define Version Copy(Full, 1, RPos(".", Full) - 1)

[Setup]
; Windows knows the app by this. It never changes.
AppId={#Id}
AppName={#Name}
AppVersion={#Version}
#if Label == ""
AppVerName={#Name}
#else
AppVerName={#Name} ({#Label})
#endif
AppPublisher={#Maker}
VersionInfoVersion={#Version}
DefaultDirName={autopf}\{#Folder}
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
DisableWelcomePage=no
; Closes the app, after asking, before its files are replaced. It also ends when asked to politely: see Quit below.
CloseApplications=yes
RestartApplications=no
MinVersion=10.0.19041
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
SetupIconFile=app.ico
UninstallDisplayIcon={app}\{#Exe}
#if Label == ""
UninstallDisplayName={#Name}
#else
UninstallDisplayName={#Name} ({#Label})
#endif
WizardStyle=modern
#define Suffix (Label == "" ? "" : "-" + Label)
#ifdef Models
OutputBaseFilename={#Program}-{#Version}-{#Arch}{#Suffix}
#else
OutputBaseFilename={#Program}-{#Version}-{#Arch}-voices-beside{#Suffix}
#endif
; Trained weights hardly get smaller; fast compression saves everyone minutes.
Compression=lzma2/fast
SolidCompression=no

[Messages]
WelcomeLabel2=This installs [name] for you alone. No administrator is needed.%n%nThe microphone for calls and games is a separate step inside the app, whenever you want it.

[Files]
Source: "{#BinDir}\{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Parts}\*"; DestDir: "{app}"; Flags: ignoreversion
#ifdef Models
Source: "{#Models}\*"; DestDir: "{app}\models"; Flags: ignoreversion recursesubdirs
#else
; A Mac leaves files with a dot in folders it has opened.
Source: "{src}\models\*"; DestDir: "{app}\models"; Excludes: ".*,manifest.json"; ExternalSize: {#VoiceBytes}; Flags: external ignoreversion recursesubdirs
#endif

[InstallDelete]
; Models of an older version.
Type: filesandordirs; Name: "{app}\models"

[Icons]
; The same identity as in the program, so that both share one place in the taskbar.
Name: "{autoprograms}\{#Name}"; Filename: "{app}\{#Exe}"; AppUserModelID: "{#Id}"

[Registry]
; "Open with" for sound files. Never their default program.
#define Open "Software\Classes\Applications\" + Exe
Root: HKCU; Subkey: "{#Open}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#Name}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "{#Open}\shell\open\command"; ValueType: string; ValueData: """{app}\{#Exe}"" ""%1"""
Root: HKCU; Subkey: "{#Open}\SupportedTypes"; ValueType: string; ValueName: ".wav"; ValueData: ""
Root: HKCU; Subkey: "{#Open}\SupportedTypes"; ValueType: string; ValueName: ".flac"; ValueData: ""
Root: HKCU; Subkey: "{#Open}\SupportedTypes"; ValueType: string; ValueName: ".mp3"; ValueData: ""
Root: HKCU; Subkey: "{#Open}\SupportedTypes"; ValueType: string; ValueName: ".m4a"; ValueData: ""
Root: HKCU; Subkey: "{#Open}\SupportedTypes"; ValueType: string; ValueName: ".aac"; ValueData: ""
Root: HKCU; Subkey: "{#Open}\SupportedTypes"; ValueType: string; ValueName: ".ogg"; ValueData: ""
Root: HKCU; Subkey: "{#Open}\SupportedTypes"; ValueType: string; ValueName: ".opus"; ValueData: ""
; Written by the app, when the user wants it to open at login. Removed with the app.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "{#Folder}"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\{#Exe}"; Description: "Open {#Name}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Can be made again at any time. Settings, takes and voices are asked about below.
Type: filesandordirs; Name: "{localappdata}\{#Folder}\cache"
Type: filesandordirs; Name: "{localappdata}\{#Folder}\logs"
Type: dirifempty; Name: "{localappdata}\{#Folder}"

[Code]
{ The app has a window that nobody sees, for messages like this one: see crates/app/src/platform/windows.rs. It fades its sound
  out, saves and ends, also when only its sign in the notification area is left. }
procedure Quit;
var
  Door: HWND;
  Tries, Code: Integer;
begin
  Door := FindWindowByClassName('{#Id}');
  if Door = 0 then
    exit;
  PostMessage(Door, 16 { WM_CLOSE }, 0, 0);
  for Tries := 1 to 100 do begin
    if FindWindowByClassName('{#Id}') = 0 then
      break;
    Sleep(100);
  end;
  { It hangs. Half of its files would stay. }
  if FindWindowByClassName('{#Id}') <> 0 then begin
    Log('The app does not end. It is stopped by force.');
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM {#Exe}', '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
  { Its files are free a moment after its windows are gone. }
  Sleep(500);
end;

#ifndef Models
function InitializeSetup: Boolean;
begin
  Result := FileExists(ExpandConstant('{src}\models\rvc\weights.bin')) and FileExists(ExpandConstant('{src}\models\files\weights.bin'));
  if not Result then
    SuppressibleMsgBox('The voices are missing.' + #13#10#13#10 + 'Copy the folder "models" so that it lies beside this installer, then start it again.', mbError, MB_OK, IDOK);
end;
#endif

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Quit;
  Result := '';
end;

function InitializeUninstall: Boolean;
begin
  Quit;
  Result := True;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Data: String;
begin
  if Step <> usPostUninstall then
    exit;
  Data := ExpandConstant('{localappdata}\{#Folder}');
  { Without a window the answer is no: nobody loses recordings by accident. }
  if DirExists(Data) and (not UninstallSilent) then
    if MsgBox('Delete your takes, your own voices and your settings too?' + #13#10#13#10 + 'This cannot be undone. Exported files in your Music folder stay.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      DelTree(Data, True, True, True);
  { VB-CABLE belongs to VB-Audio and may serve other programs. It stays; Settings, Apps removes it. }
end;
