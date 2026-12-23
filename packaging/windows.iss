; ISCC /DVersion=0.1.0 packaging\windows.iss
#ifndef Version
  #error Version fehlt: ISCC /DVersion=x.y.z
#endif

[Setup]
AppId={{057D8EBC-D200-46FB-BDA7-67A49AE24919}
AppName=Twin Panel
AppVersion={#Version}
AppPublisher=DcBexter
AppPublisherURL=https://github.com/DcBexter/twin-panel
DefaultDirName={autopf}\Twin Panel
DisableProgramGroupPage=yes
; ohne Administratorrechte in das eigene Konto, dort kann sich das Programm selbst aktualisieren
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=icon.ico
UninstallDisplayIcon={app}\icon.ico
OutputDir=..\dist
OutputBaseFilename=Twin-Panel-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"

[Files]
Source: "..\target\release\twin-panel.exe"; DestDir: "{app}"; DestName: "Twin Panel.exe"; Flags: ignoreversion
Source: "icon.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\target\LIZENZEN.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Twin Panel"; Filename: "{app}\Twin Panel.exe"; IconFilename: "{app}\icon.ico"
Name: "{autodesktop}\Twin Panel"; Filename: "{app}\Twin Panel.exe"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\Twin Panel.exe"; Description: "{cm:LaunchProgram,Twin Panel}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\Twin Panel.exe.alt"
