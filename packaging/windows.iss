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
; nur beim ersten Mal fragen, danach bleibt der gewählte Ordner
DisableDirPage=auto
DisableProgramGroupPage=yes
; ohne Administratorrechte in das eigene Konto, dort kann sich das Programm selbst aktualisieren
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=icon.ico
UninstallDisplayName=Twin Panel
UninstallDisplayIcon={app}\Twin Panel.exe
OutputDir=..\dist
OutputBaseFilename=Twin-Panel-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "..\target\release\twin-panel.exe"; DestDir: "{app}"; DestName: "Twin Panel.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\target\LIZENZEN.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Twin Panel"; Filename: "{app}\Twin Panel.exe"
Name: "{autodesktop}\Twin Panel"; Filename: "{app}\Twin Panel.exe"

[Run]
Filename: "{app}\Twin Panel.exe"; Description: "{cm:LaunchProgram,Twin Panel}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\Twin Panel.exe.alt"
