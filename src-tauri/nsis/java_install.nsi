; ChillLauncher Smart Java Detection & Installation Hook
; Checks for modern Java (version 17 or higher).
; If Java is already installed, installation finishes silently without asking.
; If Java is missing or outdated, prompts the user to download and install Java 21 LTS automatically.

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "Проверка установленной версии Java..."

  InitPluginsDir
  File "/oname=$PLUGINSDIR\check_java.ps1" "..\..\..\..\nsis\check_java.ps1"

  nsExec::ExecToStack 'powershell.exe -NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File "$PLUGINSDIR\check_java.ps1" -Check'
  Pop $0 ; Exit code (0 = modern Java found, 1 = missing or outdated)

  ${If} $0 == 0
    DetailPrint "Подходящая версия Java обнаружена. Обновление не требуется."
    Goto done_java
  ${EndIf}

  ; If Java 17+ was not found, prompt the user
  MessageBox MB_YESNOCANCEL|MB_ICONQUESTION "Для работы Minecraft необходима Java 17 или 21.$\n$\nНа вашем компьютере подходящая версия Java не найдена или устарела.$\n$\nЗагрузить и установить Java 21 LTS (Eclipse Adoptium) автоматически прямо сейчас?$\n$\n• Да — автоматическая загрузка и быстрая установка$\n• Нет — открыть официальный сайт в браузере$\n• Отмена — пропустить" /SD IDYES IDYES auto_install_java IDNO open_browser_java
  Goto done_java

auto_install_java:
  DetailPrint "Загрузка и запуск установщика Java 21 LTS..."
  nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$PLUGINSDIR\check_java.ps1" -Install'
  Goto done_java

open_browser_java:
  ExecShell "open" "https://adoptium.net/temurin/releases/?version=21"

done_java:
!macroend