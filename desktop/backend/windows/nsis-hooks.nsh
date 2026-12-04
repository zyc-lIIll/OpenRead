!macro NSIS_HOOK_POSTINSTALL
  SetRegView 64
  ReadRegStr $0 HKCU "Software\Classes\.acr" ""
  StrCmp $0 "OpenRead.ACR" register_acr
  WriteRegStr HKCU "Software\OpenRead\ACRFileAssociation" "previousDefault" "$0"
  register_acr:
  WriteRegStr HKCU "Software\Classes\.acr" "" "OpenRead.ACR"
  WriteRegStr HKCU "Software\Classes\OpenRead.ACR" "" "OpenRead 阅读档案"
  WriteRegStr HKCU "Software\Classes\OpenRead.ACR\DefaultIcon" "" "$INSTDIR\acr-file.ico,0"
  WriteRegStr HKCU "Software\Classes\OpenRead.ACR\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" --open-acr $\"%1$\""
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  SetRegView 64
  ReadRegStr $0 HKCU "Software\Classes\.acr" ""
  StrCmp $0 "OpenRead.ACR" restore_acr_extension
  Goto keep_acr_extension
  restore_acr_extension:
    ReadRegStr $1 HKCU "Software\OpenRead\ACRFileAssociation" "previousDefault"
    StrCmp $1 "" remove_acr_extension
    WriteRegStr HKCU "Software\Classes\.acr" "" "$1"
    Goto keep_acr_extension
  remove_acr_extension:
    DeleteRegValue HKCU "Software\Classes\.acr" ""
  keep_acr_extension:
  ReadRegStr $0 HKCU "Software\Classes\OpenRead.ACR\shell\open\command" ""
  StrCmp $0 "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" --open-acr $\"%1$\"" remove_acr_program keep_acr_program
  remove_acr_program:
    DeleteRegKey HKCU "Software\Classes\OpenRead.ACR"
  keep_acr_program:
  DeleteRegKey HKCU "Software\OpenRead\ACRFileAssociation"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend
