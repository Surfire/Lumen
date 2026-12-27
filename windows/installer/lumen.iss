; Lumen for Windows - Inno Setup 6.5+ Installer Script
; Per-user, zero-UAC by default ({localappdata}\Programs\Lumen).
; Override defaults via ISCC /D flags, e.g.:
;   ISCC.exe /DMyAppVersion=0.8.0 /DMySourceExe=..\target\release\lumen-win.exe /DMyCliExe=..\..\target\release\lumen.exe /DMyOutputDir=..\dist lumen.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.16.0-rc.2"
#endif

#ifndef MySourceExe
  #define MySourceExe "..\target\release\lumen-win.exe"
#endif

#ifndef MyCliExe
  #define MyCliExe "..\..\target\release\lumen.exe"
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
LanguageDetectionMethod=uilanguage
ShowLanguageDialog=no
AppMutex=Local\LumenWinLauncher
CloseApplications=yes
CloseApplicationsFilter=lumen-win.exe
RestartApplications=yes

[Languages]
; First entry ("en") is the automatic fallback when Windows UI language is outside the 8 supported locales.
; ChineseSimplified.isl and ChineseTraditional.isl are vendored from jrsoftware/issrc (is-6_7_1)
; so Inno Setup 6.7.x compiles cleanly offline across CI and local Windows builds.
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "zh_Hans"; MessagesFile: "languages\ChineseSimplified.isl"
Name: "zh_Hant"; MessagesFile: "languages\ChineseTraditional.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
en.StartupGroup=Startup:
en.LaunchOnLogin=Launch Lumen automatically when signing in to Windows
en.UninstallLumen=Uninstall Lumen
en.WebView2MissingLine1=Microsoft Edge WebView2 Evergreen Runtime was not detected on this system.
en.WebView2MissingLine2=Lumen uses WebView2 to display its search launcher and Settings UI. Installation will proceed normally, and you can install the runtime afterwards from Microsoft or via:
en.WebView2MissingOpenPrompt=Open the official Microsoft WebView2 Runtime download page now?

zh_Hans.StartupGroup=启动项：
zh_Hans.LaunchOnLogin=登录 Windows 时自动启动 Lumen
zh_Hans.UninstallLumen=卸载 Lumen
zh_Hans.WebView2MissingLine1=未检测到 Microsoft Edge WebView2 Evergreen 运行时。
zh_Hans.WebView2MissingLine2=Lumen 需要 WebView2 运行时来显示搜索启动器与设置界面。安装将继续进行，完成后你可从微软官网安装，或运行以下命令安装：
zh_Hans.WebView2MissingOpenPrompt=是否现在打开微软官方 WebView2 运行时下载页面？

zh_Hant.StartupGroup=啟動項目：
zh_Hant.LaunchOnLogin=登入 Windows 時自動啟動 Lumen
zh_Hant.UninstallLumen=解除安裝 Lumen
zh_Hant.WebView2MissingLine1=未偵測到 Microsoft Edge WebView2 Evergreen 執行階段。
zh_Hant.WebView2MissingLine2=Lumen 需要 WebView2 執行階段以顯示搜尋啟動器與設定介面。安裝將繼續進行，完成後你可從 Microsoft 官網安裝，或執行下列指令安裝：
zh_Hant.WebView2MissingOpenPrompt=是否現在開啟 Microsoft 官方 WebView2 執行階段下載頁面？

ja.StartupGroup=スタートアップ:
ja.LaunchOnLogin=Windows にサインインするときに Lumen を自動起動する
ja.UninstallLumen=Lumen をアンインストール
ja.WebView2MissingLine1=このシステムで Microsoft Edge WebView2 Evergreen ランタイムが検出されませんでした。
ja.WebView2MissingLine2=Lumen は検索ランチャーと設定画面の表示に WebView2 を使用します。インストールは通常どおり続行されます。完了後、Microsoft の公式サイトまたは次のコマンドからランタイムをインストールしてください:
ja.WebView2MissingOpenPrompt=Microsoft 公式の WebView2 ランタイムのダウンロードページを開きますか？

ko.StartupGroup=시작 프로그램:
ko.LaunchOnLogin=Windows에 로그인할 때 Lumen 자동 실행
ko.UninstallLumen=Lumen 제거
ko.WebView2MissingLine1=이 시스템에서 Microsoft Edge WebView2 Evergreen 런타임이 감지되지 않았습니다.
ko.WebView2MissingLine2=Lumen은 검색 런처와 설정 UI를 표시하기 위해 WebView2를 사용합니다. 설치는 정상적으로 계속되며, 설치 후 Microsoft 공식 사이트 또는 다음 명령으로 런타임을 설치할 수 있습니다:
ko.WebView2MissingOpenPrompt=Microsoft 공식 WebView2 런타임 다운로드 페이지를 여시겠습니까?

fr.StartupGroup=Démarrage :
fr.LaunchOnLogin=Lancer Lumen automatiquement à la connexion Windows
fr.UninstallLumen=Désinstaller Lumen
fr.WebView2MissingLine1=Microsoft Edge WebView2 Evergreen Runtime n'a pas été détecté sur ce système.
fr.WebView2MissingLine2=Lumen utilise WebView2 pour afficher son lanceur de recherche et ses paramètres. L'installation va se poursuivre normalement et vous pourrez installer le runtime ensuite depuis Microsoft ou via :
fr.WebView2MissingOpenPrompt=Ouvrir maintenant la page officielle de téléchargement de WebView2 Runtime ?

de.StartupGroup=Autostart:
de.LaunchOnLogin=Lumen automatisch bei der Windows-Anmeldung starten
de.UninstallLumen=Lumen deinstallieren
de.WebView2MissingLine1=Microsoft Edge WebView2 Evergreen Runtime wurde auf diesem System nicht gefunden.
de.WebView2MissingLine2=Lumen verwendet WebView2 für die Anzeige des Such-Launchers und der Einstellungen. Die Installation wird normal fortgesetzt; die Runtime kann anschließend von Microsoft oder per Befehl installiert werden:
de.WebView2MissingOpenPrompt=Offizielle Microsoft-Downloadseite für die WebView2 Runtime jetzt öffnen?

es.StartupGroup=Inicio:
es.LaunchOnLogin=Iniciar Lumen automáticamente al iniciar sesión en Windows
es.UninstallLumen=Desinstalar Lumen
es.WebView2MissingLine1=No se detectó Microsoft Edge WebView2 Evergreen Runtime en este sistema.
es.WebView2MissingLine2=Lumen utiliza WebView2 para mostrar su lanzador de búsqueda y la configuración. La instalación continuará con normalidad y podrás instalar el runtime después desde Microsoft o mediante:
es.WebView2MissingOpenPrompt=¿Abrir ahora la página oficial de descarga de WebView2 Runtime de Microsoft?

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "launchonlogin"; Description: "{cm:LaunchOnLogin}"; GroupDescription: "{cm:StartupGroup}"; Flags: checkedonce

[Files]
Source: "{#MySourceExe}"; DestDir: "{app}"; DestName: "lumen-win.exe"; Flags: ignoreversion
Source: "{#MyCliExe}"; DestDir: "{app}"; DestName: "lumen.exe"; Flags: ignoreversion
Source: "..\..\scripts\gemma-assets.json"; DestDir: "{app}"; DestName: "gemma-assets.json"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE"; Flags: ignoreversion
Source: "..\..\THIRD_PARTY.md"; DestDir: "{app}"; DestName: "THIRD_PARTY.md"; Flags: ignoreversion

[Icons]
Name: "{group}\Lumen"; Filename: "{app}\lumen-win.exe"; WorkingDir: "{app}"; IconFilename: "{app}\lumen-win.exe"
Name: "{group}\{cm:UninstallLumen}"; Filename: "{uninstallexe}"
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
  WebView2OfficialDownloadUrl = 'https://go.microsoft.com/fwlink/p/?LinkId=2124703';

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
var
  ErrorCode: Integer;
begin
  Result := True;
  if (not WizardSilent()) and (not IsWebView2Installed()) then
  begin
    if SuppressibleMsgBox(
      CustomMessage('WebView2MissingLine1') + #13#10 + #13#10 +
      CustomMessage('WebView2MissingLine2') + #13#10 +
      '  winget install Microsoft.EdgeWebView2Runtime' + #13#10 +
      '  ' + WebView2OfficialDownloadUrl + #13#10 + #13#10 +
      CustomMessage('WebView2MissingOpenPrompt'),
      mbInformation,
      MB_YESNO,
      IDNO
    ) = IDYES then
    begin
      ShellExec('open', WebView2OfficialDownloadUrl, '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
    end;
  end;
end;
