@echo off
setlocal
echo CHECKPOINT 40 script=[%~nx0] directory=[%~dp0]
echo arguments=[%*]
set "found=%~$PATH:1"
if not defined found exit /b 90
shift /1
"%found%" bridge "%~1" "%~2"
endlocal & exit /b %ERRORLEVEL%
