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
  #define AppVersion "0.1.15"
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
; The running hub is stopped explicitly in PrepareToInstall, before [Files]
; replaces its binaries. Inno's Restart Manager must not do it instead: it stops
; services without starting them again and leaves orphaned children holding
; their parent's port. CloseApplications=no makes any still-locked file an
; error that aborts the install rather than a half-stopped hub.
CloseApplications=no
RestartApplications=no

[Files]
; staging\lucid\runtime-cuda\* ships when the deps archive has the CUDA build,
; and is installed by the recursive entry below; a deps archive without it
; installs only the Vulkan runtime\lucid\runtime as before. The custom
; uninstaller removes the whole {app} folder, so runtime-cuda goes too.
Source: "{#StagingDir}\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion
; Carried inside the installer and run from {tmp} in PrepareToInstall. The copy
; of hubctl.ps1 already on disk belongs to the old version and has no
; update-prep action, so the stop logic must travel with the new installer.
Source: "{#StagingDir}\scripts\update-prep.ps1"; DestDir: "{app}\scripts"; Flags: dontcopy

[InstallDelete]
; Replace code folders wholesale so files removed or renamed by a new version
; do not linger. Data and configuration live under {commonappdata} and are
; never touched here.
Type: filesandordirs; Name: "{app}\scripts"
Type: filesandordirs; Name: "{app}\service"
Type: filesandordirs; Name: "{app}\lucid"
Type: filesandordirs; Name: "{app}\searxng"

[Icons]
Name: "{group}\TownCompute dashboard"; Filename: "{app}\scripts\open-dashboard.cmd"; IconFilename: "{app}\service\towncompute-service.exe"; Check: IsHubMode
Name: "{group}\Start TownCompute"; Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\hubctl.ps1"" start"; Flags: runminimized
Name: "{group}\Stop TownCompute"; Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\hubctl.ps1"" stop"; Flags: runminimized

[Run]
; Configure and start run from [Code] (CurStepChanged), which reads their result.
Filename: "{app}\scripts\open-dashboard.cmd"; Description: "Open TownCompute"; Flags: shellexec nowait postinstall skipifsilent; Check: OfferDashboard

[Code]
const
  { The exit code of an install whose setup step failed. update-rollback.ps1
    reads it: the files are in place, TownCompute is not set up. }
  ConfigureFailedExitCode = 9;

var
  ModePage: TInputOptionWizardPage;
  JoinPage: TInputQueryWizardPage;
  ConfigureFailed: Boolean;

function GetInstalledMode: String;
var
  Lines: TArrayOfString;
  I: Integer;
  Line: String;
begin
  Result := '';
  if not LoadStringsFromFile(ExpandConstant('{commonappdata}\TownCompute\config\hub.env'), Lines) then exit;
  for I := 0 to GetArrayLength(Lines) - 1 do
  begin
    Line := Trim(Lines[I]);
    if Pos('TOWNCOMPUTE_MODE=', Line) = 1 then
    begin
      Result := Trim(Copy(Line, Length('TOWNCOMPUTE_MODE=') + 1, Length(Line)));
      exit;
    end;
  end;
end;

procedure InitializeWizard;
var
  InstalledMode: String;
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
  { An upgrade must not silently turn a helper into a hub: preselect the mode
    already installed and say so. A fresh install still defaults to a hub. }
  InstalledMode := GetInstalledMode;
  if InstalledMode = 'helper' then
  begin
    ModePage.Values[0] := False;
    ModePage.Values[1] := True;
    ModePage.SubCaptionLabel.Caption :=
      'This computer is installed as a helper. Keep "Helper" selected to upgrade without changing its role.';
  end
  else
  begin
    ModePage.Values[0] := True;
    if InstalledMode = 'hub' then
      ModePage.SubCaptionLabel.Caption :=
        'This computer is installed as a main hub. Keep "Main hub" selected to upgrade without changing its role.';
  end;
  { Shown only when "Helper" is picked on a computer that is not one already. }
  JoinPage := CreateInputQueryPage(ModePage.ID,
    'Join a hub',
    'Paste the join code from the hub.',
    'On the hub computer, open "Your computers" and choose "Invite a computer". Copy the code that starts with tcjoin1. and paste it here.');
  JoinPage.Add('Join code:', False);
end;

{ The same rule as the service, the Linux/macOS trigger and role-switch.ps1:
  "tcjoin1." then base64url characters only, at most 4096 characters. }
function IsJoinCode(Code: String): Boolean;
var
  I: Integer;
  C: Char;
begin
  Result := False;
  if Length(Code) > 4096 then exit;
  if Copy(Code, 1, 8) <> 'tcjoin1.' then exit;
  if Length(Code) = 8 then exit;
  for I := 9 to Length(Code) do
  begin
    C := Code[I];
    if not (((C >= 'A') and (C <= 'Z')) or ((C >= 'a') and (C <= 'z')) or
            ((C >= '0') and (C <= '9')) or (C = '-') or (C = '_')) then exit;
  end;
  Result := True;
end;

{ An upgrade of an existing helper keeps its role and needs no code. }
function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if (JoinPage <> nil) and (PageID = JoinPage.ID) then
    Result := ModePage.Values[0] or (GetInstalledMode = 'helper');
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (JoinPage <> nil) and (CurPageID = JoinPage.ID) then
  begin
    JoinPage.Values[0] := Trim(JoinPage.Values[0]);
    if not IsJoinCode(JoinPage.Values[0]) then
    begin
      MsgBox('That is not a TownCompute join code. It starts with tcjoin1. and has no spaces. Copy it again from the hub''s "Your computers" page.', mbError, MB_OK);
      Result := False;
    end;
  end;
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
  { The page value only when the page was shown (a new helper); otherwise a
    silent /JOIN= switch, or nothing (an upgrade keeps its saved join). }
  if (JoinPage <> nil) and (not ModePage.Values[0]) and (Trim(JoinPage.Values[0]) <> '') then
  begin
    Result := Trim(JoinPage.Values[0]);
    exit;
  end;
  Result := ExpandConstant('{param:JOIN|}');
end;

function IsHubMode: Boolean;
begin
  { Empty means "keep the installed mode"; treat it as a hub so a silent
    repair install of a hub keeps its dashboard shortcut. }
  Result := GetMode('') <> 'helper';
end;

{ Stop the running hub before [Files] replaces its binaries, the same way the
  hand upgrade does. Postgres, LUCID with its children, the dashboard service
  and the supervisor all stop; [Run] starts them again afterwards and waits. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
  PrepScript: String;
  Parameters: String;
begin
  Result := '';
  NeedsRestart := False;
  { A fresh install has nothing running. }
  if not FileExists(ExpandConstant('{commonappdata}\TownCompute\config\hub.env')) then exit;

  ExtractTemporaryFile('update-prep.ps1');
  PrepScript := ExpandConstant('{tmp}\update-prep.ps1');
  Parameters := '-NoProfile -ExecutionPolicy Bypass -File "' + PrepScript + '"' +
    ' -InstallDir "' + ExpandConstant('{app}') + '"' +
    ' -Root "' + ExpandConstant('{commonappdata}\TownCompute') + '"';
  Log('Stopping the running hub: powershell.exe ' + Parameters);
  if not Exec('powershell.exe', Parameters, '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    Result := 'TownCompute could not run its update preparation. Nothing was changed.';
    exit;
  end;
  if ResultCode <> 0 then
  begin
    Result := 'TownCompute could not stop its running parts (exit code ' +
      IntToStr(ResultCode) + '). See ' +
      ExpandConstant('{commonappdata}\TownCompute\logs\update-prep.log') +
      ' and run the installer again.';
    exit;
  end;
  Log('The running hub is stopped.');
end;

function OfferDashboard: Boolean;
begin
  Result := IsHubMode and not ConfigureFailed;
end;

function SetupFailedDir: String;
begin
  Result := ExpandConstant('{commonappdata}\TownCompute\data');
end;

function ConfigureLog: String;
begin
  Result := ExpandConstant('{commonappdata}\TownCompute-configure.log');
end;

function ConfigureFailedText: String;
begin
  Result := 'TownCompute was copied to this computer, but setting it up did not work. ' +
    'It is not ready to use.' + #13#10#13#10 +
    'The reason is in this file:' + #13#10 + ConfigureLog + #13#10#13#10 +
    'Fix the cause, then run this installer again.';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if CurStep <> ssPostInstall then exit;
  WizardForm.StatusLabel.Caption := 'Configuring TownCompute...';
  if not Exec(ExpandConstant('{app}\scripts\configure-and-log.cmd'),
    '-Mode "' + GetMode('') + '" -Join "' + GetJoin('') + '"', '', SW_HIDE,
    ewWaitUntilTerminated, ResultCode) then ResultCode := -1;
  ConfigureFailed := ResultCode <> 0;
  { The hub's update status shows this file: after an update from the
    dashboard nobody sees this wizard. A run that succeeds removes it. }
  if ConfigureFailed then
  begin
    if DirExists(SetupFailedDir) then
      SaveStringToFile(SetupFailedDir + '\setup-failed.txt', 'configure failed', False);
  end
  else
    DeleteFile(SetupFailedDir + '\setup-failed.txt');
  { Start runs either way: an upgrade may still be able to run. }
  WizardForm.StatusLabel.Caption := 'Starting TownCompute...';
  if not Exec(ExpandConstant('{app}\scripts\hubctl-and-log.cmd'), '', '', SW_HIDE,
    ewWaitUntilTerminated, ResultCode) then Log('TownCompute could not be started.');
  if ConfigureFailed then
  begin
    Log('Configure failed. See ' + ConfigureLog);
    SuppressibleMsgBox(ConfigureFailedText, mbCriticalError, MB_OK, IDOK);
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if ConfigureFailed then Result := ConfigureFailedExitCode;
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
  if ConfigureFailed then
  begin
    WizardForm.FinishedHeadingLabel.Caption := 'TownCompute is not set up';
    WizardForm.FinishedLabel.Caption := ConfigureFailedText;
    WizardForm.FinishedLabel.Height := WizardForm.FinishedLabel.Height + 120;
    exit;
  end;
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
