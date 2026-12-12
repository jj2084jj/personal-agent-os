; Inno Setup script for Personal Agent OS (Windows 64-bit native installer)
; Produces PersonalAgentOS-Setup.exe with Start Menu & Desktop icons.

#define MyAppName "Personal Agent OS"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "Personal Agent OS"
#define MyAppExeName "pao-desktop.exe"

[Setup]
AppId={{8E2C4F6A-9D1B-4C7A-B3E5-2A7F90C1D4E2}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\Programs\PersonalAgentOS
DefaultGroupName={#MyAppName}
PrivilegesRequired=lowest
OutputDir=out
OutputBaseFilename=PersonalAgentOS-Setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayIcon={app}\{#MyAppExeName}

[Languages]
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "stage\pao-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "stage\pao-host.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "stage\browser-bridge.mjs"; DestDir: "{app}"; Flags: ignoreversion
Source: "stage\package.json"; DestDir: "{app}"; Flags: ignoreversion
Source: "stage\node_modules\*"; DestDir: "{app}\node_modules"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "stage\ai-company\*"; DestDir: "{app}\ai-company"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "stage\apps\village-web\dist\*"; DestDir: "{app}\apps\village-web\dist"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent
