; Tagsort installer for Windows (Inno Setup 6).
; Installs for the current user only, so neither installing nor the built-in
; updater (which runs this silently) needs an administrator prompt.
; Build: iscc /DAppVersion=0.3.0 packaging\windows\tagsort.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define Root "..\.."

[Setup]
AppId={{00B03651-D04C-4518-9A8C-8CAAC80494E3}
AppName=Tagsort
AppVersion={#AppVersion}
AppVerName=Tagsort {#AppVersion}
AppPublisher=Antoine Rossi
AppPublisherURL=https://github.com/Antoinenz/tagsort
AppUpdatesURL=https://github.com/Antoinenz/tagsort/releases
DefaultDirName={localappdata}\Programs\Tagsort
DisableDirPage=auto
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#Root}\dist
OutputBaseFilename=tagsort-setup-windows-x86_64
SetupIconFile={#Root}\assets\icon.ico
UninstallDisplayIcon={app}\tagsort.exe
UninstallDisplayName=Tagsort
LicenseFile={#Root}\LICENSE
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Root}\target\release\tagsort.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Tagsort"; Filename: "{app}\tagsort.exe"
Name: "{autodesktop}\Tagsort"; Filename: "{app}\tagsort.exe"; Tasks: desktopicon

[Run]
; Also runs after a silent install, which is how the updater restarts the app.
Filename: "{app}\tagsort.exe"; Description: "{cm:LaunchProgram,Tagsort}"; Flags: nowait postinstall
