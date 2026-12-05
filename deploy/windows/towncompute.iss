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
UninstallDisplayName=TownCompute
UninstallDisplayIcon={app}\service\towncompute-service.exe
SetupLogging=yes

[Files]
Source: "{#StagingDir}\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
Name: "{group}\TownCompute dashboard"; Filename: "{app}\scripts\open-dashboard.cmd"; IconFilename: "{app}\service\towncompute-service.exe"; Check: IsHubMode
Name: "{group}\Start TownCompute"; Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\hubctl.ps1"" start"; Flags: runminimized
Name: "{group}\Stop TownCompute"; Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\hubctl.ps1"" stop"; Flags: runminimized

[Run]
Filename: "{app}\scripts\configure-and-log.cmd"; Parameters: "-Mode ""{code:GetMode}"" -Join ""{code:GetJoin}"""; StatusMsg: "Configuring TownCompute..."; Flags: runhidden waituntilterminated
Filename: "{app}\scripts\hubctl-and-log.cmd"; StatusMsg: "Starting TownCompute..."; Flags: runhidden waituntilterminated
Filename: "{app}\scripts\open-dashboard.cmd"; Description: "Open TownCompute"; Flags: shellexec nowait postinstall skipifsilent; Check: IsHubMode

[Code]
var
  ModePage: TInputOptionWizardPage;

procedure InitializeWizard;
begin
  { A silent install or an explicit /MODE= switch skips the page. }
  if WizardSilent then exit;
  if ExpandConstant('{param:MODE|}') <> '' then exit;
  ModePage := CreateInputOptionPage(wpWelcome,
    'How will this computer be used?',
    'Choose how this computer helps TownCompute.',
    'A main hub keeps the organization''s data and serves the dashboard. A helper only adds its AI power to a hub.',
    True, False);
  ModePage.Add('Main hub (this is the computer everyone opens)');
  ModePage.Add('Helper (adds its AI power to a hub)');
  ModePage.Values[0] := True;
end;

function GetMode(Param: String): String;
begin
  if ModePage <> nil then
  begin
    if ModePage.Values[0] then Result := 'hub' else Result := 'helper';
    exit;
  end;
  { No page (silent install): only an explicit /MODE= decides. Empty keeps
    the mode already installed, which configure.ps1 reads from hub.env. }
  Result := ExpandConstant('{param:MODE|}');
  if (Result <> 'hub') and (Result <> 'helper') then Result := '';
end;

function GetJoin(Param: String): String;
begin
  Result := ExpandConstant('{param:JOIN|}');
end;

function IsHubMode: Boolean;
begin
  { Empty means "keep the installed mode"; treat it as a hub so a silent
    repair install of a hub keeps its dashboard shortcut. }
  Result := GetMode('') <> 'helper';
end;

procedure CurPageChanged(CurPageID: Integer);
var
  AdvicePath: String;
  Lines: TArrayOfString;
  I: Integer;
  Text: String;
begin
  { The installer's hardware check warns, but never blocks. Show the plain
    advice on the last page; a silent install keeps it in the configure log. }
  if CurPageID <> wpFinished then exit;
  AdvicePath := ExpandConstant('{commonappdata}\TownCompute\data\hardware-check.txt');
  if not FileExists(AdvicePath) then exit;
  if not LoadStringsFromFile(AdvicePath, Lines) then exit;
  Text := '';
  for I := 0 to GetArrayLength(Lines) - 1 do
    Text := Text + Lines[I] + #13#10;
  WizardForm.FinishedLabel.Caption :=
    WizardForm.FinishedLabel.Caption + #13#10#13#10 + Text;
  WizardForm.FinishedLabel.Height := WizardForm.FinishedLabel.Height + 120;
end;
