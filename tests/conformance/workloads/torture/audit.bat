@echo off
"%TORTURE_ROOT%\native tools\audit.exe" launch via-bat %*
exit /b %ERRORLEVEL%
