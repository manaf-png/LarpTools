; Built by build.ps1, which passes AppName, AppVersion and Stage.
#define AppId "{{6E1B7C52-6C0B-4D0B-9C8E-5B7D0A3C2F41}"

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppName}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableWelcomePage=no
DisableDirPage=no
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename={#AppName}-{#AppVersion}-setup
SetupIconFile=..\crates\app\ui\icon.ico
UninstallDisplayIcon={app}\{#AppName}.exe
Compression=lzma2/normal
SolidCompression=yes
LZMAUseSeparateProcess=yes
LZMANumBlockThreads=6
WizardStyle=modern
CloseApplications=yes

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppName}.exe"; AppUserModelID: "{#AppName}.App"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppName}.exe"; AppUserModelID: "{#AppName}.App"; Tasks: desktopicon

[Registry]
; The app writes this itself for notifications; it only needs removing.
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\{#AppName}.App"; Flags: dontcreatekey uninsdeletekey

[Run]
Filename: "{app}\{#AppName}.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; yt-dlp updates itself and may leave files the installer does not know.
Type: filesandordirs; Name: "{app}\bin-tools"
