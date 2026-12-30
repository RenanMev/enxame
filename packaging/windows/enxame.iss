; Instala só para a pessoa atual: não pede senha de administrador.
[Setup]
AppId={{6E9B4C0E-6B0B-4B6E-9A43-3F0B7B5E1D27}
AppName=Enxame
AppVersion={#Version}
AppPublisher=RenanMev
AppPublisherURL=https://github.com/RenanMev/enxame
DefaultDirName={localappdata}\Programs\Enxame
DefaultGroupName=Enxame
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\..\LICENSE
SetupIconFile=enxame.ico
UninstallDisplayIcon={app}\enxame.exe
OutputDir=..\..\dist
OutputBaseFilename=enxame-{#Version}-windows-x64-instalador
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktop"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\..\target\release\enxame.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\enxame-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\fonts\LICENSE-*.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Enxame"; Filename: "{app}\enxame-app.exe"; IconFilename: "{app}\enxame.exe"
Name: "{autodesktop}\Enxame"; Filename: "{app}\enxame-app.exe"; IconFilename: "{app}\enxame.exe"; Tasks: desktop

[Run]
Filename: "{app}\enxame-app.exe"; Description: "{cm:LaunchProgram,Enxame}"; Flags: nowait postinstall skipifsilent
