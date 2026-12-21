; Inno Setup script. Build with:
;   iscc /DAppVersion=0.1.0 /DSourceDir=C:\path\to\dist packaging\windows\installer.iss
; SourceDir must contain claude-ide.exe, LICENSE-MIT, LICENSE-APACHE, NOTICE and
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
DefaultDirName={autopf}\claude-ide
DefaultGroupName=Sennit
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#SourceDir}
OutputBaseFilename=claude-ide-{#AppVersion}-windows-x64-setup
SetupIconFile=..\icons\icon.ico
UninstallDisplayIcon={app}\claude-ide.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
DisableProgramGroupPage=yes
LicenseFile={#SourceDir}\LICENSE-MIT

[Files]
Source: "{#SourceDir}\claude-ide.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD_PARTY_LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

; Shortcuts from before the rename (the app was called claude-ide).
[InstallDelete]
Type: files; Name: "{autoprograms}\claude-ide.lnk"
Type: files; Name: "{autodesktop}\claude-ide.lnk"

[Icons]
Name: "{autoprograms}\Sennit"; Filename: "{app}\claude-ide.exe"
Name: "{autodesktop}\Sennit"; Filename: "{app}\claude-ide.exe"; Tasks: desktopicon

; Lists the app under "Open with" in Explorer (it does not become the default for anything).
[Registry]
Root: HKA; Subkey: "Software\Classes\Applications\claude-ide.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "Sennit"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\claude-ide.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\claude-ide.exe"" ""%1"""

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Run]
Filename: "{app}\claude-ide.exe"; Description: "Start Sennit"; Flags: nowait postinstall skipifsilent
