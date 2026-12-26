; Inno Setup 6 script. Build the app first, then open this file and press Compile.
[Setup]
AppName=CFP
AppVersion=2.5.0
DefaultDirName={localappdata}\Programs\CFP
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
OutputDir=installer-output
OutputBaseFilename=CFP-Setup
Compression=lzma2
SolidCompression=yes

[Files]
Source: "CFP-runtime\CFP\*"; DestDir: "{app}"; Excludes: "User\*,*.log"; Flags: recursesubdirs ignoreversion

[Icons]
Name: "{autoprograms}\CFP"; Filename: "{app}\CFP.exe"
Name: "{autodesktop}\CFP"; Filename: "{app}\CFP.exe"

[Run]
Filename: "{app}\CFP.exe"; Flags: nowait postinstall skipifsilent
