; TownCompute hub installer (Inno Setup 6/7), built as a no-loader setup.
;
; UseSetupLdr=no is deliberate: Windows Sandbox and Smart App Control can block
; the unsigned setup engine Inno's loader extracts. build.ps1 wraps this
; no-loader setup and its .bin files in the single-file launcher, which installs
; it and then swaps in the tc-uninstall.exe uninstaller.
;
; Built by build.ps1, which passes StagingDir, OutDir, AppVersion and
; OutputBase. Installs the hub under %ProgramFiles%\TownCompute: the Rust
; service with its built dashboard, LUCID with its llama.cpp runtime, and
; PostgreSQL. Secrets and data go to %ProgramData%\TownCompute.

#ifndef StagingDir
  #define StagingDir "C:\dev\tc-build\win3\stage"
#endif
#ifndef OutDir
  #define OutDir "C:\dev\tc-build\win3\out"
#endif
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef OutputBase
  #define OutputBase "TownCompute-Setup-inner"
#endif

[Setup]
AppId={{6B0E2A8E-5A4B-4B7E-9D3A-7A1C2F0B9E12}
AppName=TownCompute
AppVersion={#AppVersion}
AppPublisher=TownCompute
DefaultDirName={autopf}\TownCompute
DefaultGroupName=TownCompute
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutDir}
OutputBaseFilename={#OutputBase}
UseSetupLdr=no
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=TownCompute hub
UninstallDisplayIcon={app}\service\towncompute-service.exe
SetupLogging=yes

[Files]
Source: "{#StagingDir}\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
Name: "{group}\TownCompute dashboard"; Filename: "{app}\scripts\open-dashboard.cmd"; IconFilename: "{app}\service\towncompute-service.exe"
Name: "{group}\Start TownCompute hub"; Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\hubctl.ps1"" start"; Flags: runminimized
Name: "{group}\Stop TownCompute hub"; Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\hubctl.ps1"" stop"; Flags: runminimized

[Run]
Filename: "{app}\scripts\configure-and-log.cmd"; StatusMsg: "Configuring the hub (secrets, database, service)..."; Flags: runhidden waituntilterminated
Filename: "{app}\scripts\hubctl-and-log.cmd"; StatusMsg: "Starting the hub..."; Flags: runhidden waituntilterminated
Filename: "{app}\scripts\open-dashboard.cmd"; Description: "Open TownCompute"; Flags: shellexec nowait postinstall skipifsilent
