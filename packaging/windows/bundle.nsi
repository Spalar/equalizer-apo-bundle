Unicode true
RequestExecutionLevel user
Name "EQ APO"
OutFile "..\..\dist\EqApoModern-Setup.exe"
SilentInstall silent
SetCompressor /SOLID lzma

Section "Install"
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "..\..\dist\bundle-stage\eqapo-bootstrap.exe"
  File "..\..\dist\bundle-stage\eqapo-setup.exe"
  File "..\..\dist\bundle-stage\eqapo-modern.exe"
  File "..\..\dist\bundle-stage\eqapo-elevated-helper.exe"
  File "..\..\dist\bundle-stage\EqualizerAPO-x64-1.4.2.exe"
  File "..\..\dist\bundle-stage\THIRD_PARTY_LICENSES.md"
  ExecWait '"$PLUGINSDIR\eqapo-bootstrap.exe"' $0
  IfErrors launch_failed
  SetOutPath "$TEMP"
  SetErrorLevel $0
  Quit
launch_failed:
  SetErrorLevel 1
  MessageBox MB_ICONSTOP "Could not start setup. Download the installer again and retry."
SectionEnd
