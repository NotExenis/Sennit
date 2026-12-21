; Inno Setup script. Build with:
;   iscc /DAppVersion=0.1.0 /DSourceDir=C:\path\to\dist packaging\windows\installer.iss
; SourceDir must contain sennit.exe, LICENSE-MIT, LICENSE-APACHE, NOTICE and
; THIRD_PARTY_LICENSES.txt. Installs for the current user (no administrator rights needed).
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist"
#endif

[Setup]
AppId={{d3124cc0-cbcb-4a87-8f91-f88e99bbd80f}
AppName=Sennit
AppVersion={#AppVersion}
AppPublisher=The contributors
AppPublisherURL=https://github.com/NotExenis/Sennit
AppSupportURL=https://github.com/NotExenis/Sennit/issues
DefaultDirName={autopf}\Sennit
DefaultGroupName=Sennit
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#SourceDir}
OutputBaseFilename=sennit-{#AppVersion}-windows-x64-setup
SetupIconFile=..\icons\icon.ico
UninstallDisplayIcon={app}\sennit.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
DisableProgramGroupPage=yes
ChangesEnvironment=yes
LicenseFile={#SourceDir}\LICENSE-MIT

[Files]
Source: "{#SourceDir}\sennit.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD_PARTY_LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

; Files from before the rename (the app was called claude-ide).
[InstallDelete]
Type: files; Name: "{app}\claude-ide.exe"
Type: files; Name: "{autoprograms}\claude-ide.lnk"
Type: files; Name: "{autodesktop}\claude-ide.lnk"

[Icons]
Name: "{autoprograms}\Sennit"; Filename: "{app}\sennit.exe"
Name: "{autodesktop}\Sennit"; Filename: "{app}\sennit.exe"; Tasks: desktopicon

; Lists the app under "Open with" in Explorer (it does not become the default for anything).
[Registry]
Root: HKA; Subkey: "Software\Classes\Applications\sennit.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "Sennit"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\sennit.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\sennit.exe"" ""%1"""

; `sennit` in a terminal: the folder goes on the PATH of the user (or of everyone, for an
; installation by an administrator).
Root: HKA; Subkey: "{code:EnvironmentKey}"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NotOnPath
; The old name's "Open with" entry.
Root: HKA; Subkey: "Software\Classes\Applications\claude-ide.exe"; ValueType: none; Flags: deletekey

[Tasks]
Name: "addtopath"; Description: "Add Sennit to PATH, so you can start it with ""sennit"" in a terminal"
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Run]
Filename: "{app}\sennit.exe"; Description: "Start Sennit"; Flags: nowait postinstall skipifsilent

[Code]
function EnvironmentKey(Param: String): String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function CurrentPath(var Value: String): Boolean;
begin
  Result := RegQueryStringValue(HKA, EnvironmentKey(''), 'Path', Value);
end;

function NotOnPath: Boolean;
var
  Value: String;
begin
  Result := not CurrentPath(Value)
    or (Pos(';' + Uppercase(ExpandConstant('{app}')) + ';', ';' + Uppercase(Value) + ';') = 0);
end;

{ Takes only our own folder out of PATH again. }
procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Value, Ours: String;
  At: Integer;
begin
  if (Step <> usPostUninstall) or not CurrentPath(Value) then
    exit;
  Ours := ';' + ExpandConstant('{app}');
  At := Pos(Uppercase(Ours) + ';', Uppercase(Value) + ';');
  if At > 0 then
  begin
    Delete(Value, At, Length(Ours));
    RegWriteExpandStringValue(HKA, EnvironmentKey(''), 'Path', Value);
  end;
end;
