; RXScope installer.
; Scope: per user. The application writes its configuration, logs and recordings beside the executable, so the install directory must be writable by the operator. Lowest privileges also means no elevation prompt.

#define AppName "RXScope"
#define AppVersion "0.4"
#define AppExe "rxscope.exe"

; Build output. The executable and the translations are taken from one directory, so they come from one revision; a wording file older than the binary leaves new controls labelled by their key.
#define BuildDir "..\target\release"

; The COM object is built for a 32 bit target and has a path of its own.
#define OmniRigDir "..\target\i686-pc-windows-msvc\release"

[Setup]
AppId={{8F3A2C10-4D71-4E8B-9A55-3E7C1B0D6F42}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=RA0FF
VersionInfoVersion={#AppVersion}

; Resolves to %LOCALAPPDATA%\Programs\RXScope under lowest privileges.
DefaultDirName={autopf}\{#AppName}
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog

; One program, so no group page.
DisableProgramGroupPage=yes
DisableWelcomePage=no

OutputDir=..\dist
OutputBaseFilename=rxscope-{#AppVersion}-setup
SetupIconFile=..\assets\rxscope.ico
UninstallDisplayIcon={app}\{#AppExe}

; 64 bit only: the renderer is built and tested against 64 bit Vulkan drivers.
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

; No Vulkan check: the executable reports a missing driver in a message box at startup.

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[Files]
Source: "{#BuildDir}\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion

; Translations: overrides of the built in English wording; a missing file falls back to English. template.lang is excluded, the application writes it when the directory is absent. The source may hold no translation at all.
Source: "{#BuildDir}\lang\*.lang"; DestDir: "{app}\lang"; \
    Excludes: "template.lang"; Flags: ignoreversion skipifsourcedoesntexist

; Transceiver descriptions, read from this directory at startup and editable in place.
Source: "..\rigs\*.ini"; DestDir: "{app}\rigs"; Flags: ignoreversion

; Prefix database: optional. Without it calls are listed without a country.
Source: "..\data\cty.dat"; DestDir: "{app}\data"; \
    Flags: ignoreversion skipifsourcedoesntexist

; COM object: 32 bit, because an in process server loads in the bitness of its client and OmniRig clients are 32 bit. Optional: the application does not use it; it is for a logging program.
Source: "{#OmniRigDir}\detent_omnirig.dll"; DestDir: "{app}"; Tasks: omnirig; \
    Flags: ignoreversion skipifsourcedoesntexist

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

; Unchecked: registration claims the OmniRig name when nothing else holds it. The module does not displace an existing registration.
Name: "omnirig"; Description: "{cm:RegisterOmniRig}"; Flags: unchecked

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; \
    Flags: nowait postinstall skipifsilent

; Uninstall: nothing is listed for removal. The configuration, the station list, the logs and the recordings are written by the application, so the uninstaller leaves them in place.

[Code]
{ Registrar that matches the library.
  SysWOW64: the registrar loads the module into its own process, and a 64 bit one cannot load a 32 bit library; it reports the file as invalid. }
function Registrar: String;
begin
  Result := ExpandConstant('{syswow64}\regsvr32.exe');
end;

function LibraryPath: String;
begin
  Result := ExpandConstant('{app}\detent_omnirig.dll');
end;

{ Marker of a registration that succeeded.
  Read on uninstall, so a removal that registered nothing does not run the registrar. Stored under the current user, where the class itself is registered, so neither step needs privileges. }
procedure MarkRegistered(state: Boolean);
begin
  if state then
    RegWriteDWordValue(HKCU, 'Software\RXScope', 'OmniRigRegistered', 1)
  else
    RegDeleteValue(HKCU, 'Software\RXScope', 'OmniRigRegistered');
end;

function WasRegistered: Boolean;
begin
  Result := RegValueExists(HKCU, 'Software\RXScope', 'OmniRigRegistered');
end;

procedure CurStepChanged(step: TSetupStep);
var
  code: Integer;
begin
  if (step <> ssPostInstall) or (not WizardIsTaskSelected('omnirig')) then
    Exit;
  if not FileExists(LibraryPath) then
    Exit;

  { The silent flag suppresses the message box of the registrar, so the exit code is the only report of the outcome. The module logs every key it wrote; the message below names that log. }
  if ShellExec('', Registrar, '/s "' + LibraryPath + '"',
               '', SW_HIDE, ewWaitUntilTerminated, code) and (code = 0) then
  begin
    MarkRegistered(True);
  end
  else
  begin
    { Reported, not fatal: the receiver works without the interface, and a rollback would remove the part that works. }
    MsgBox(CustomMessage('OmniRigFailed'), mbInformation, MB_OK);
  end;
end;

procedure CurUninstallStepChanged(step: TUninstallStep);
var
  code: Integer;
begin
  { Runs before the files are removed: the entry point that removes the keys is inside the library. }
  if (step <> usUninstall) or (not WasRegistered) then
    Exit;
  if FileExists(LibraryPath) then
    ShellExec('', Registrar, '/u /s "' + LibraryPath + '"',
              '', SW_HIDE, ewWaitUntilTerminated, code);
  MarkRegistered(False);
end;

[CustomMessages]
en.RegisterOmniRig=Register the OmniRig compatible interface
en.OmniRigFailed=The interface could not be registered. The receiver is installed and works; only the connection for other programs is missing. The module records every key it wrote in register.log beside its configuration.
ru.RegisterOmniRig=Зарегистрировать интерфейс, совместимый с OmniRig
ru.OmniRigFailed=Интерфейс зарегистрировать не удалось. Приёмник установлен и работает, отсутствует только связь для других программ. Модуль записал каждый ключ, который тронул, в register.log рядом со своей конфигурацией.