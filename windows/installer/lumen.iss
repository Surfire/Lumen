; Lumen for Windows - Inno Setup 6 Installer Script
; Per-user, zero-UAC by default ({localappdata}\Programs\Lumen).
; Override defaults via ISCC /D flags, e.g.:
;   ISCC.exe /DMyAppVersion=0.8.0-rc.10 /DMySourceExe=..\target\release\lumen-win.exe /DMyOutputDir=..\dist lumen.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.8.0-rc.10"
#endif

#ifndef MySourceExe
  #define MySourceExe "..\target\release\lumen-win.exe"
#endif

#ifndef MyOutputDir
  #define MyOutputDir "..\dist"
#endif

[Setup]
AppId={{D4B1B53A-7B77-4D62-9A55-74A9D6D5E82C}}
AppName=Lumen
AppVersion={#MyAppVersion}
AppVerName=Lumen {#MyAppVersion}
AppPublisher=Lumen
AppPublisherURL=https://github.com/Surfire/Lumen
AppSupportURL=https://github.com/Surfire/Lumen/issues
AppUpdatesURL=https://github.com/Surfire/Lumen/releases
DefaultDirName={localappdata}\Programs\Lumen
DefaultGroupName=Lumen
AllowNoIcons=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\lumen.ico
UninstallDisplayIcon={app}\lumen-win.exe
UninstallDisplayName=Lumen
OutputDir={#MyOutputDir}
OutputBaseFilename=Lumen-{#MyAppVersion}-win64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
AppMutex=Local\LumenWinLauncher
CloseApplications=yes
CloseApplicationsFilter=lumen-win.exe
RestartApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "launchonlogin"; Description: "Launch Lumen automatically when signing in to Windows"; GroupDescription: "Startup:"; Flags: checkedonce

[Files]
Source: "{#MySourceExe}"; DestDir: "{app}"; DestName: "lumen-win.exe"; Flags: ignoreversion
Source: "..\..\scripts\gemma-assets.json"; DestDir: "{app}"; DestName: "gemma-assets.json"; Flags: ignoreversion

[Icons]
Name: "{group}\Lumen"; Filename: "{app}\lumen-win.exe"; WorkingDir: "{app}"; IconFilename: "{app}\lumen-win.exe"
Name: "{group}\Uninstall Lumen"; Filename: "{uninstallexe}"
Name: "{userdesktop}\Lumen"; Filename: "{app}\lumen-win.exe"; WorkingDir: "{app}"; IconFilename: "{app}\lumen-win.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Lumen"; ValueData: """{app}\lumen-win.exe"" --background"; Flags: uninsdeletevalue createvalueifdoesntexist; Tasks: launchonlogin

[Run]
Filename: "{app}\lumen-win.exe"; Description: "{cm:LaunchProgram,Lumen}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Remove runtime logs or staging leftovers in {app} while preserving user data/index in {localappdata}\Lumen.
Type: files; Name: "{app}\*.log"
Type: files; Name: "{app}\*.tmp"
Type: files; Name: "{app}\*.old"
Type: dirifempty; Name: "{app}"

[Code]
const
  WebView2ClientGuid = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';

function IsValidWebView2Version(Version: String): Boolean;
var
  Trimmed: String;
begin
  Trimmed := Trim(Version);
  Result := (Trimmed <> '') and (Trimmed <> '0.0.0.0');
end;

function IsWebView2Installed(): Boolean;
var
  Version: String;
  SubKeyWow64: String;
  SubKeyClient: String;
begin
  Result := False;
  Version := '';
  SubKeyWow64 := 'SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\' + WebView2ClientGuid;
  SubKeyClient := 'Software\Microsoft\EdgeUpdate\Clients\' + WebView2ClientGuid;

  if RegQueryStringValue(HKLM, SubKeyWow64, 'pv', Version) and IsValidWebView2Version(Version) then
  begin
    Result := True;
    Exit;
  end;

  if RegQueryStringValue(HKCU, SubKeyClient, 'pv', Version) and IsValidWebView2Version(Version) then
  begin
    Result := True;
    Exit;
  end;

  if RegQueryStringValue(HKLM32, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\' + WebView2ClientGuid, 'pv', Version) and IsValidWebView2Version(Version) then
  begin
    Result := True;
    Exit;
  end;
end;

function InitializeSetup(): Boolean;
begin
  Result := True;
  if (not WizardSilent()) and (not IsWebView2Installed()) then
  begin
    SuppressibleMsgBox(
      'Microsoft Edge WebView2 Evergreen Runtime was not detected on this system.' + #13#10 + #13#10 +
      'Lumen uses WebView2 to display its search launcher and Settings UI. Installation will proceed normally, ' +
      'and you can install the runtime afterwards from Microsoft or via:' + #13#10 +
      '  winget install Microsoft.EdgeWebView2Runtime',
      mbInformation,
      MB_OK,
      IDOK
    );
  end;
end;
