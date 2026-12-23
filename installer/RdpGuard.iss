; RdpGuard installer (Inno Setup 6). Build: tools\build-installer.ps1, or
;   ISCC installer\RdpGuard.iss   (after cargo build --release -p rdpguard)
; Output: dist\RdpGuard-<version>-setup.exe

#define Exe "..\target\release\rdpguard.exe"
#if !FileExists(Exe)
  #error "target\release\rdpguard.exe is missing: run cargo build --release -p rdpguard first"
#endif
#define AppVersion GetStringFileInfo(Exe, "ProductVersion")

[Setup]
AppId={{6F3B2A91-4C7E-4E0B-9D7A-2B5C8E1F4A63}
AppName=RdpGuard
AppVersion={#AppVersion}
AppVerName=RdpGuard {#AppVersion}
AppPublisher=RdpGuard
DefaultDirName={autopf}\RdpGuard
DefaultGroupName=RdpGuard
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=RdpGuard-{#AppVersion}-setup
SetupIconFile=..\crates\rdpguard\icons\remote-desktop.ico
UninstallDisplayIcon={app}\rdpguard.exe
UninstallDisplayName=RdpGuard
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Close a running RdpGuard window before replacing its exe. The service runs from
; %ProgramData%\RdpGuard\service, so it never locks {app}.
CloseApplications=yes
RestartApplications=no
ShowLanguageDialog=auto
ChangesEnvironment=yes

[Languages]
Name: "hebrew"; MessagesFile: "compiler:Languages\Hebrew.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
; Stopping the service narrows RDP (firewall::revert_for_shutdown): say so before a remote user is locked out.
hebrew.ConfirmUninstall=להסיר את %1?%n%nאחרי ההסרה רק כתובות ב"מורשים תמיד" יוכלו להתחבר ב-RDP. בנעילת חירום הגישה תישאר סגורה לכולם. אם התחברת מרחוק והכתובת שלך לא ברשימה, ייתכן שתינעל בחוץ.
english.ConfirmUninstall=Remove %1?%n%nAfter the removal, only addresses in "Always allowed" can connect over RDP. In an emergency lockdown, access stays closed to everyone. If you are connected remotely and your address is not on the list, you may be locked out.

[CustomMessages]
hebrew.ServiceTask=התקן והפעל את שירות RdpGuard (מומלץ)
english.ServiceTask=Install and start the RdpGuard service (recommended)
hebrew.ServiceStatus=מתקין את השירות...
english.ServiceStatus=Installing the service...

[Tasks]
Name: "service"; Description: "{cm:ServiceTask}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
; GPUI is linked into the exe; Apache-2.0 asks for a copy of its license.
Source: "..\third_party\gpui-pre\LICENSE-APACHE"; DestDir: "{app}"; DestName: "LICENSE-GPUI.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RdpGuard"; Filename: "{app}\rdpguard.exe"
Name: "{autodesktop}\RdpGuard"; Filename: "{app}\rdpguard.exe"; Tasks: desktopicon

[Registry]
; Puts rdpguard on PATH for the CLI (rdpguard status, rdpguard open 60, ...).
Root: HKLM; Subkey: "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"; \
  ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; \
  Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
; Copies the exe to %ProgramData%\RdpGuard\service and (re)registers the service. On an upgrade
; this also replaces the old service binary, so the "service runs another version" banner clears.
Filename: "{app}\rdpguard.exe"; Parameters: "service install"; StatusMsg: "{cm:ServiceStatus}"; \
  Flags: runhidden waituntilterminated; Tasks: service
; A postinstall entry runs as the original, non-elevated user by default; rdpguard.exe requires
; administrator rights, so that fails with error 740. runascurrentuser keeps Setup's elevation.
Filename: "{app}\rdpguard.exe"; Description: "{cm:LaunchProgram,RdpGuard}"; \
  Flags: nowait postinstall skipifsilent runascurrentuser

[UninstallRun]
; Stops and deletes the service and the brute-force block rule. Fails harmlessly if it is not installed.
Filename: "{app}\rdpguard.exe"; Parameters: "service uninstall"; Flags: runhidden waituntilterminated; \
  RunOnceId: "RemoveService"
; The service is gone by now, so any rdpguard.exe left is an open window (or tray icon).
Filename: "{sys}\taskkill.exe"; Parameters: "/f /im rdpguard.exe"; Flags: runhidden waituntilterminated; \
  RunOnceId: "CloseUi"

[UninstallDelete]
; Only the service binary. User data (lists, tasks, settings, logs) in %ProgramData%\RdpGuard is kept.
Type: filesandordirs; Name: "{commonappdata}\RdpGuard\service"

[Code]
function NeedsAddPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKLM, 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment', 'Path', Path) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

procedure RemovePath(Dir: string);
var
  Path: string;
  P: Integer;
begin
  if not RegQueryStringValue(HKLM, 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment', 'Path', Path) then
    exit;
  P := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';');
  if P = 0 then
    exit;
  // Dir starts at Path[P]. Drop it with the ';' before it, or after it when it comes first.
  if P = 1 then
    Delete(Path, 1, Length(Dir) + 1)
  else
    Delete(Path, P - 1, Length(Dir) + 1);
  RegWriteExpandStringValue(HKLM, 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment', 'Path', Path);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemovePath(ExpandConstant('{app}'));
end;
