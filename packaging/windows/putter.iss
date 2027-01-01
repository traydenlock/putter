; The installer for Windows. packaging/windows/build.sh runs it.
#define Version "0.31.0"
[Setup]
AppId=dev.putter.Putter
AppName=Putter
AppVersion={#Version}
AppPublisher=The Putter project
AppPublisherURL=https://github.com/traydenlock/putter
DefaultDirName={autopf}\Putter
DisableProgramGroupPage=yes
; For this user alone, without administrator rights, unless asked otherwise.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
LicenseFile={#Files}\licenses\LICENSE
SetupIconFile=putter.ico
UninstallDisplayIcon={app}\putter.exe
OutputDir={#Out}
OutputBaseFilename=Putter-{#Version}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes
CloseApplications=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Files}\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[Icons]
Name: "{autoprograms}\Putter"; Filename: "{app}\putter.exe"; AppUserModelID: "dev.putter.Putter"
Name: "{autodesktop}\Putter"; Filename: "{app}\putter.exe"; AppUserModelID: "dev.putter.Putter"; Tasks: desktopicon

[Registry]
; Offers Putter under "Open with" for these files. It takes over no file type.
Root: HKA; Subkey: "Software\Classes\Applications\putter.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "Putter"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\putter.exe\shell\open\command"; ValueType: string; ValueData: """{app}\putter.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\Applications\putter.exe\SupportedTypes"; ValueType: string; ValueName: ".rdp"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\Applications\putter.exe\SupportedTypes"; ValueType: string; ValueName: ".vv"; ValueData: ""

[Run]
Filename: "{app}\putter.exe"; Description: "{cm:LaunchProgram,Putter}"; Flags: nowait postinstall skipifsilent
