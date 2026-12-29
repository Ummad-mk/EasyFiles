#ifndef ReleaseDir
  #error Pass the EasyFiles release folder with /DReleaseDir=...
#endif

#ifndef AppIcon
  #error Pass the EasyFiles icon path with /DAppIcon=...
#endif

#ifndef AppVersion
  #error Pass the release version with /DAppVersion=...
#endif

[Setup]
AppId={{2D2864DF-33AE-4C4B-B8FD-A355BEC5A691}
AppName=EasyFiles
AppVersion={#AppVersion}
AppPublisher=Gelen Medya
DefaultDirName={localappdata}\Programs\EasyFiles
DefaultGroupName=EasyFiles
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
UninstallDisplayIcon={app}\easyfiles.exe
VersionInfoVersion={#AppVersion}
VersionInfoDescription=EasyFiles Setup
SetupIconFile={#AppIcon}
OutputDir=.
OutputBaseFilename=Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked
Name: "startwithwindows"; Description: "Open EasyFiles when I sign in to Windows"; Flags: unchecked

[Files]
Source: "{#ReleaseDir}\easyfiles.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ReleaseDir}\directlook.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ReleaseDir}\easyfiles-elevated.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ReleaseDir}\easyfiles_dialog.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ReleaseDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\EasyFiles"; Filename: "{app}\easyfiles.exe"; WorkingDir: "{app}"; AppUserModelID: "velopack.easyfiles"
Name: "{userdesktop}\EasyFiles"; Filename: "{app}\easyfiles.exe"; WorkingDir: "{app}"; AppUserModelID: "velopack.easyfiles"; Tasks: desktopicon
Name: "{userstartup}\EasyFiles"; Filename: "{app}\easyfiles.exe"; WorkingDir: "{app}"; Tasks: startwithwindows

[Run]
Filename: "{app}\easyfiles.exe"; WorkingDir: "{app}"; Description: "{cm:LaunchProgram,EasyFiles}"; Flags: nowait postinstall skipifsilent
