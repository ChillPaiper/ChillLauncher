@echo off
setlocal
set "CHILLSERVER_HOME=%~dp0data"
"%~dp0chillctl.exe" %*
exit /b %errorlevel%
