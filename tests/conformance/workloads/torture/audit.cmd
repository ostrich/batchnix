@echo off
"%TORTURE_ROOT%\native tools\audit.exe" launch via-cmd %*
exit /b %ERRORLEVEL%
