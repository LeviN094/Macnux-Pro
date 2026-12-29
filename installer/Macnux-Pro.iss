; Macnux Pro — Windows 10 & 11 Inno Setup 6 Installer Script
; Supports both interactive 1-click installation AND silent zero-UAC auto-updates:
;   Macnux-Pro-Setup-vX.Y.Z.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS

#ifndef AppVersion
  #define AppVersion "1.1.0"
#endif
#ifndef AppTag
  #define AppTag "v1.1.0"
#endif

[Setup]
AppId={{8F6C2B54-3E9A-4D72-9A41-6C9F12E8B4A1}
AppName=Macnux Pro
AppVersion={#AppVersion}
AppVerName=Macnux Pro {#AppVersion}
AppPublisher=Macnux Pro
AppPublisherURL=https://github.com/LeviN094/Macnux-Pro
AppSupportURL=https://github.com/LeviN094/Macnux-Pro/issues
AppUpdatesURL=https://github.com/LeviN094/Macnux-Pro/releases
DefaultDirName={localappdata}\MacnuxPro
DefaultGroupName=Macnux Pro
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=Macnux-Pro-Setup-{#AppTag}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=yes
UninstallDisplayIcon={app}\Macnux-Pro.exe
UninstallDisplayName=Macnux Pro {#AppVersion}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startup"; Description: "Launch Macnux Pro automatically when Windows starts"; GroupDescription: "Startup:"

[Dirs]
Name: "{userappdata}\MacnuxPro\icons"

[Files]
Source: "..\target\release\Macnux-Pro.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\Macnux-Pro-watchdog.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Macnux Pro"; Filename: "{app}\Macnux-Pro.exe"
Name: "{autodesktop}\Macnux Pro"; Filename: "{app}\Macnux-Pro.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "MacnuxPro"; ValueData: """{app}\Macnux-Pro.exe"""; Tasks: startup; Flags: uninsdeletevalue

[Run]
; Always launch after interactive install (user can uncheck) AND auto-relaunch after silent auto-update!
Filename: "{app}\Macnux-Pro.exe"; Description: "Launch Macnux Pro now"; Flags: nowait postinstall skipifsilent
Filename: "{app}\Macnux-Pro.exe"; Flags: nowait skipifnotsilent

[UninstallRun]
; Gracefully stop Macnux Pro before uninstall so Macnux-Pro-watchdog restores native Windows Taskbar
Filename: "taskkill.exe"; Parameters: "/IM Macnux-Pro.exe"; Flags: runhidden; RunOnceId: "StopMacnuxPro"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  // Ensure any running instance closes cleanly before replacing Macnux-Pro.exe
  Exec('taskkill.exe', '/IM Macnux-Pro.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(500);
  Exec('taskkill.exe', '/F /IM Macnux-Pro.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(300);
  Result := '';
end;
